//! Physical cursor positions are hints, valid only for one pager generation.
use super::view::{Layout, Page};
use super::*;
use crate::pager::PageRef;
use std::collections::VecDeque;
use std::rc::Weak;

/// Private ownership boundary: even writes outside the tree editor invalidate
/// positions. Rc identities cannot wrap or be reused while a cursor holds one.
pub(super) struct TrackedPager<P> {
    pub inner: P,
    pub generation: Rc<()>,
    parsed: BTreeMap<Pgno, (Weak<[u8]>, Layout)>,
    parsed_order: VecDeque<Pgno>,
}
impl<P> TrackedPager<P> {
    pub(super) fn new(inner: P) -> Self {
        Self {
            inner,
            generation: Rc::new(()),
            parsed: BTreeMap::new(),
            parsed_order: VecDeque::new(),
        }
    }
    fn invalidate(&mut self) {
        self.generation = Rc::new(());
    }
}
impl<P: Pager> TrackedPager<P> {
    pub(super) fn write_btree_page(
        &mut self,
        pg: Pgno,
        bytes: &[u8],
        layout: Layout,
    ) -> Result<()> {
        self.write(pg, bytes)?;
        // The editor preserves a validated page's layout, or the rebalance
        // serializer constructs it. Read back to use the pager's actual image
        // identity (page 1's pager-owned header bytes may have changed).
        let image = self.inner.read(pg)?;
        if self
            .parsed
            .insert(pg, (Rc::downgrade(&image), layout))
            .is_none()
        {
            self.parsed_order.push_back(pg);
        }
        Ok(())
    }
    pub(super) fn read_btree_page(&mut self, pg: Pgno, kind: TreeKind) -> Result<Page> {
        let image = self.read(pg)?;
        let weak = Rc::downgrade(&image);
        if let Some((old, layout)) = self.parsed.get(&pg)
            && old.ptr_eq(&weak)
        {
            if layout.kind != kind {
                return Err(corrupt("inconsistent B-tree page kind"));
            }
            return Ok(Page {
                image,
                pg,
                layout: *layout,
            });
        }
        for _ in 0..2 {
            // Rc<[u8]>'s allocation survives its last strong owner while a Weak
            // remains. Reap expired proofs incrementally so scans do not retain an
            // entire file after the pager has evicted the page images.
            if let Some(old) = self.parsed_order.pop_front() {
                if self
                    .parsed
                    .get(&old)
                    .is_some_and(|(image, _)| image.strong_count() == 0)
                {
                    self.parsed.remove(&old);
                } else {
                    self.parsed_order.push_back(old);
                }
            }
        }
        let count = self.inner.page_count()?;
        let page = Page::parse(image, pg, kind, self.page_size(), self.usable_size(), count)?;
        if self.parsed.insert(pg, (weak, page.layout)).is_none() {
            self.parsed_order.push_back(pg);
        }
        Ok(page)
    }
}
impl<P: Pager> Pager for TrackedPager<P> {
    fn page_size(&self) -> usize {
        self.inner.page_size()
    }
    fn usable_size(&self) -> usize {
        self.inner.usable_size()
    }
    fn txn_state(&self) -> TxnState {
        self.inner.txn_state()
    }
    fn begin_read(&mut self) -> Result<()> {
        self.invalidate();
        self.inner.begin_read()
    }
    fn begin_write(&mut self) -> Result<()> {
        self.invalidate();
        self.inner.begin_write()
    }
    fn commit(&mut self) -> Result<()> {
        self.parsed.clear();
        self.parsed_order.clear();
        self.invalidate();
        self.inner.commit()
    }
    fn rollback(&mut self) -> Result<()> {
        self.parsed.clear();
        self.parsed_order.clear();
        self.invalidate();
        self.inner.rollback()
    }
    fn page_count(&mut self) -> Result<Pgno> {
        self.inner.page_count()
    }
    fn freelist_count(&mut self) -> Result<u32> {
        self.inner.freelist_count()
    }
    fn read(&mut self, pg: Pgno) -> Result<PageRef> {
        if pg == pending_byte_page(self.page_size()) {
            return Err(corrupt("reference to lock-byte page"));
        }
        self.inner.read(pg)
    }
    fn write(&mut self, pg: Pgno, data: &[u8]) -> Result<()> {
        // Invalidate before forwarding: an error may follow partial work.
        self.invalidate();
        self.inner.write(pg, data)
    }
    fn allocate(&mut self) -> Result<Pgno> {
        self.invalidate();
        self.inner.allocate()
    }
    fn free(&mut self, pg: Pgno) -> Result<()> {
        self.invalidate();
        self.inner.free(pg)
    }
    fn savepoint(&mut self) -> Result<SavepointId> {
        self.inner.savepoint()
    }
    fn release(&mut self, sp: SavepointId) -> Result<()> {
        self.inner.release(sp)
    }
    fn rollback_to(&mut self, sp: SavepointId) -> Result<()> {
        self.parsed.clear();
        self.parsed_order.clear();
        self.invalidate();
        self.inner.rollback_to(sp)
    }
}

#[derive(Clone)]
pub(super) struct Frame {
    pub pg: Pgno,
    pub node: Page,
    // Ancestors name the edge to the next frame; the final frame names a cell.
    pub slot: usize,
}
pub(super) type Path = Vec<Frame>;

#[derive(Clone)]
pub(super) struct Cache {
    pub generation: Rc<()>,
    // An empty path with a bookmark means the bookmarked entry is absent.
    pub path: Path,
    pub key: Option<Bookmark>,
}
impl<P: Pager> PagedBtree<P> {
    fn push_frame(&mut self, path: &mut Path, pg: Pgno, kind: TreeKind) -> Result<()> {
        if path.len() >= 64 || path.iter().any(|f| f.pg == pg) {
            return Err(corrupt("B-tree cycle or excessive depth"));
        }
        let node = self.read_page(pg, kind)?;
        node.validate_position(path.is_empty())?;
        path.push(Frame { pg, node, slot: 0 });
        Ok(())
    }

    fn descend_extreme(
        &mut self,
        path: &mut Path,
        mut pg: Pgno,
        kind: TreeKind,
        last: bool,
    ) -> Result<()> {
        loop {
            self.push_frame(path, pg, kind)?;
            let f = path
                .last_mut()
                .ok_or_else(|| corrupt("missing cursor frame"))?;
            f.slot = if last { f.node.n } else { 0 };
            if f.node.leaf {
                if f.node.n == 0 {
                    path.clear();
                } else if last {
                    f.slot -= 1;
                }
                return Ok(());
            }
            pg = f.node.child(f.slot)?;
        }
    }

    pub(super) fn extreme(&mut self, root: Pgno, kind: TreeKind, last: bool) -> Result<Path> {
        let mut path = Vec::new();
        if self.pager.page_count()? != 0 {
            self.descend_extreme(&mut path, root, kind, last)?;
        }
        Ok(path)
    }

    pub(super) fn search(
        &mut self,
        root: Pgno,
        kind: TreeKind,
        probe: &Probe<'_>,
        op: SeekOp,
    ) -> Result<Path> {
        let mut path = Vec::new();
        if root == 1 && self.pager.page_count()? == 0 {
            return Ok(path);
        }
        self.search_page(root, kind, probe, op, &mut path)?;
        if op == SeekOp::Eq
            && let Some(f) = path.last()
        {
            let cell = f.node.cell(f.slot)?;
            if self.compare_body(cell.rowid, cell.body, probe)? != Ordering::Equal {
                path.clear();
            }
        }
        Ok(path)
    }

    fn search_page(
        &mut self,
        pg: Pgno,
        kind: TreeKind,
        probe: &Probe<'_>,
        op: SeekOp,
        path: &mut Path,
    ) -> Result<bool> {
        self.push_frame(path, pg, kind)?;
        let depth = path.len() - 1;
        let node = path[depth].node.clone();
        let backwards = matches!(op, SeekOp::Le | SeekOp::Lt);
        let boundary = self.page_bound(&node, probe, matches!(op, SeekOp::Gt | SeekOp::Le))?;
        let slot = if backwards {
            boundary.checked_sub(1)
        } else {
            Some(boundary)
        };
        path[depth].slot = boundary;
        if !node.leaf {
            let child = node.child(boundary)?;
            if self.search_page(child, kind, probe, op, path)? {
                return Ok(true);
            }
            if kind == TreeKind::Table {
                // Deleted table dividers can leave a gap before the sibling.
                let sibling = if backwards {
                    boundary.checked_sub(1)
                } else {
                    boundary.checked_add(1)
                };
                if let Some(i) = sibling.filter(|&i| i <= node.n) {
                    path[depth].slot = i;
                    if self.search_page(node.child(i)?, kind, probe, op, path)? {
                        return Ok(true);
                    }
                }
                path.pop();
                return Ok(false);
            }
        }
        if let Some(slot) = slot.filter(|&i| i < node.n) {
            path[depth].slot = slot;
            return Ok(true);
        }
        path.pop();
        Ok(false)
    }

    pub(super) fn advance_path(
        &mut self,
        path: &mut Path,
        kind: TreeKind,
        backwards: bool,
    ) -> Result<()> {
        let Some(current) = path.last_mut() else {
            return Ok(());
        };
        if !current.node.leaf {
            // Index order is child(i), record(i), child(i+1).
            if !backwards {
                current.slot += 1;
            }
            let pg = current.node.child(current.slot)?;
            return self.descend_extreme(path, pg, kind, backwards);
        }
        let next = if backwards {
            current.slot.checked_sub(1)
        } else {
            current.slot.checked_add(1)
        };
        if let Some(slot) = next.filter(|&i| i < current.node.n) {
            current.slot = slot;
            return Ok(());
        }
        path.pop();
        while let Some(parent) = path.last_mut() {
            let slot = if backwards {
                parent.slot.checked_sub(1)
            } else {
                Some(parent.slot)
            };
            if let Some(slot) = slot.filter(|&i| i < parent.node.n) {
                parent.slot = slot;
                if kind == TreeKind::Index {
                    return Ok(());
                }
                if !backwards {
                    parent.slot += 1;
                }
                let pg = parent.node.child(parent.slot)?;
                return self.descend_extreme(path, pg, kind, backwards);
            }
            path.pop();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::txn_pager::TxnPager;
    use crate::vfs::MemoryVfs;

    #[test]
    fn direct_pager_writes_and_failed_edits_invalidate_positions() {
        let mut b =
            PagedBtree::new(TxnPager::open(MemoryVfs::new(), "db", true, 512, 0, 0).unwrap());
        b.begin_write().unwrap();
        let root = b.create_tree(TreeKind::Table).unwrap();
        let mut c = b.table_cursor(root).unwrap();
        b.table_insert(&mut c, 7, b"before").unwrap();
        b.first(&mut c).unwrap();
        let original = b.read_page(root, TreeKind::Table).unwrap();
        let at = original.cell(0).unwrap().start + 2;
        let mut bytes = original.image.to_vec();
        bytes[at..at + 6].copy_from_slice(b"after!");
        let sp = b.savepoint().unwrap();
        b.pager.write(root, &bytes).unwrap();
        let mut out = Vec::new();
        b.payload(&mut c, &mut out).unwrap();
        assert_eq!(out, b"after!");
        b.rollback_to(sp).unwrap();
        b.payload(&mut c, &mut out).unwrap();
        assert_eq!(out, b"before");

        let pages = b.pager.page_count().unwrap();
        let mut during = c.clone();
        let error = b
            .edit(|this| {
                // Fail after both overflow allocation and a leaf write. The public
                // mutations use this same edit savepoint for error atomicity.
                this.make_entry(TreeKind::Table, 7, Vec::new(), &[42; 2000], &[])?;
                this.pager.write(root, &bytes)?;
                this.payload(&mut during, &mut out)?;
                assert_eq!(out, b"after!");
                Err(mica_types::Error::new(
                    ResultCode::IoErr,
                    "injected edit failure",
                ))
            })
            .unwrap_err();
        assert_eq!(error.code, ResultCode::IoErr);
        assert_eq!(b.pager.page_count().unwrap(), pages);
        for reader in [&mut c, &mut during] {
            b.payload(reader, &mut out).unwrap();
            assert_eq!(out, b"before");
        }
        assert!(b.integrity_check(&[1, root], 10).unwrap().is_empty());
    }

    #[test]
    fn cold_scans_do_not_retain_evicted_page_images() {
        let mut b =
            PagedBtree::new(TxnPager::open(MemoryVfs::new(), "db", true, 512, 0, 0).unwrap());
        b.begin_write().unwrap();
        let root = b.create_tree(TreeKind::Table).unwrap();
        let mut c = b.table_cursor(root).unwrap();
        for id in 0..2000 {
            b.table_insert(&mut c, id, &[42; 100]).unwrap();
        }
        b.commit().unwrap();
        b.begin_read().unwrap();
        let mut c = b.table_cursor(root).unwrap();
        let mut valid = b.first(&mut c).unwrap();
        while valid {
            valid = b.next(&mut c).unwrap();
        }
        assert!(
            b.pager.parsed.len() <= 16,
            "{} retained page allocations",
            b.pager.parsed.len()
        );
    }
}
