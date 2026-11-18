//! Validated page images. Cell bodies borrow the image; records are decoded only
//! when visited. Validation is independent of record materialization.
use super::incremental::{Cell, Node};
use super::page::{local_size, mark, u16_at, varint};
use super::*;
use crate::pager::PageRef;

#[derive(Clone, Copy)]
pub(super) struct Layout {
    pub kind: TreeKind,
    pub leaf: bool,
    pub n: usize,
    pub h: usize,
    pub header: usize,
    pub top: usize,
    pub usable: usize,
    pub free: usize,
}

#[derive(Clone)]
pub(super) struct Page {
    pub image: PageRef,
    pub pg: Pgno,
    pub layout: Layout,
}
impl std::ops::Deref for Page {
    type Target = Layout;
    fn deref(&self) -> &Layout {
        &self.layout
    }
}

pub(super) struct CellRef<'a> {
    pub rowid: i64,
    pub body: &'a [u8],
    pub start: usize,
    pub size: usize,
    pub length: usize,
}

impl Page {
    pub(super) fn parse(
        image: PageRef,
        pg: Pgno,
        kind: TreeKind,
        size: usize,
        usable: usize,
        count: Pgno,
    ) -> Result<Self> {
        if image.len() != size || usable < 480 || usable > image.len() {
            return Err(corrupt("invalid page geometry"));
        }
        let p = &image[..usable];
        let h = if pg == 1 { 100 } else { 0 };
        let leaf = match (kind, p.get(h)) {
            (TreeKind::Table, Some(13)) | (TreeKind::Index, Some(10)) => true,
            (TreeKind::Table, Some(5)) | (TreeKind::Index, Some(2)) => false,
            _ => return Err(corrupt("inconsistent B-tree page kind")),
        };
        let header = h + if leaf { 8 } else { 12 };
        let n = u16_at(p, h + 3)?;
        let top = match u16_at(p, h + 5)? {
            0 => 65536,
            top => top,
        };
        if header + n * 2 > top || top > usable || p[h + 7] > 60 {
            return Err(corrupt("invalid cell area or fragment count"));
        }
        let mut page = Self {
            image,
            pg,
            layout: Layout {
                kind,
                leaf,
                n,
                h,
                header,
                top,
                usable,
                free: top - header - n * 2,
            },
        };
        page.validate(count)?;
        Ok(page)
    }

    pub(super) fn validate_position(&self, root: bool) -> Result<()> {
        // Only page 1 may have a zero-cell interior root (sqlite3.c:75621).
        // Temporary empty nodes are repaired before an operation returns.
        if self.n == 0 && (!root || (!self.leaf && self.pg != 1)) {
            return Err(corrupt("empty non-root or interior B-tree page"));
        }
        Ok(())
    }

    pub(super) fn cell(&self, slot: usize) -> Result<CellRef<'_>> {
        self.cell_at(slot, false)
    }

    // Logical integrity cursors follow findCell's masked pointer, independently
    // of the physical check's content-area diagnostics (sqlite3.c:71250-71253).
    pub(super) fn diagnostic_cell(&self, slot: usize) -> Result<CellRef<'_>> {
        self.cell_at(slot, true)
    }

    fn cell_at(&self, slot: usize, diagnostic: bool) -> Result<CellRef<'_>> {
        if slot >= self.n {
            return Err(corrupt("cell index outside page"));
        }
        let p = &self.image[..self.usable];
        let pointer = u16_at(p, self.header + 2 * slot)?;
        let start = if diagnostic {
            pointer & (self.image.len() - 1)
        } else {
            pointer
        };
        if !diagnostic && start < self.top {
            return Err(corrupt("cell points outside content area"));
        }
        let body_start = start + if self.leaf { 0 } else { 4 };
        let mut pos = body_start;
        // sqlite3.c:71223–71462, btreeParseCellPtr and cellSizePtr:
        // table dividers have only a rowid; all other cells carry a payload.
        let (rowid, length) = if self.kind == TreeKind::Table && !self.leaf {
            (varint(p, &mut pos)? as i64, 0)
        } else {
            let length = varint(p, &mut pos)?;
            if length > 0x7fff_ffff {
                return Err(corrupt("payload length exceeds database"));
            }
            let length = length as usize;
            let rowid = if self.kind == TreeKind::Table {
                varint(p, &mut pos)? as i64
            } else {
                0
            };
            let local = local_size(self.usable, self.kind, length);
            pos = pos
                .checked_add(local + if local < length { 4 } else { 0 })
                .ok_or_else(|| corrupt("cell offset overflow"))?;
            (rowid, length)
        };
        let size = (pos - start).max(4);
        if start + size > self.usable {
            return Err(corrupt("cell crosses page end"));
        }
        let body = p
            .get(body_start..pos)
            .ok_or_else(|| corrupt("cell crosses page end"))?;
        Ok(CellRef {
            rowid,
            body,
            start,
            size,
            length,
        })
    }

    pub(super) fn rowid(&self, slot: usize) -> Result<i64> {
        if self.kind != TreeKind::Table || slot >= self.n {
            return Err(corrupt("invalid table cell index"));
        }
        let p = &self.image[..self.usable];
        let mut pos = u16_at(p, self.header + 2 * slot)?;
        if self.leaf {
            varint(p, &mut pos)?; // Skip payload length, without inspecting payload.
        } else {
            pos += 4;
        }
        Ok(varint(p, &mut pos)? as i64)
    }

    pub(super) fn child(&self, slot: usize) -> Result<Pgno> {
        self.child_at(slot, false)
    }

    pub(super) fn diagnostic_child(&self, slot: usize) -> Result<Pgno> {
        self.child_at(slot, true)
    }

    fn child_at(&self, slot: usize, diagnostic: bool) -> Result<Pgno> {
        if self.leaf || slot > self.n {
            return Err(corrupt("missing child"));
        }
        let p = &self.image[..self.usable];
        let at = if slot == self.n {
            self.h + 8
        } else {
            let pointer = u16_at(p, self.header + 2 * slot)?;
            if diagnostic {
                pointer & (self.image.len() - 1)
            } else {
                pointer
            }
        };
        u32_at(p, at)
    }

    fn validate(&mut self, count: Pgno) -> Result<()> {
        // Preserve read_node's corruption checks, without allocating Cell bodies.
        // A weak image-identity cache remembers this proof, not decoded records.
        let mut used = vec![false; self.usable];
        let mut free = u16_at(&self.image, self.h + 1)?;
        let mut freebytes = 0;
        while free != 0 {
            if free < self.top {
                return Err(corrupt("freeblock before content area"));
            }
            let next = u16_at(&self.image, free)?;
            let len = u16_at(&self.image, free + 2)?;
            if len < 4 || (next != 0 && next <= free + len + 3) {
                return Err(corrupt("invalid freeblock chain"));
            }
            mark(&mut used, free, len)?;
            freebytes += len;
            free = next;
        }
        let mut previous = None;
        for slot in 0..self.n {
            let c = self.cell(slot)?;
            if c.length as u64 > u64::from(count) * self.usable as u64 {
                return Err(corrupt("payload length exceeds database"));
            }
            mark(&mut used, c.start, c.size)?;
            if self.kind == TreeKind::Table && previous.is_some_and(|r| r >= c.rowid) {
                return Err(corrupt("table keys out of order"));
            }
            previous = Some(c.rowid);
        }
        if !self.leaf {
            for slot in 0..=self.n {
                let child = self.child(slot)?;
                if child == 0 || child > count || child == self.pg {
                    return Err(corrupt("invalid child page or cycle"));
                }
            }
        }
        // SQLite checkTreePage (sqlite3.c:81011–81049) counts ALL uncovered
        // bytes, not just runs shorter than four. pageFindSlot (71843–71855)
        // can leave 1–3 bytes beside existing fragments when reusing a block.
        // Their combined run is valid if the header accounts for every byte.
        let fragments = used[self.top..]
            .iter()
            .filter(|&&occupied| !occupied)
            .count();
        if fragments != usize::from(self.image[self.h + 7]) {
            return Err(corrupt("fragment accounting mismatch"));
        }
        self.layout.free += freebytes + fragments;
        Ok(())
    }

    pub(super) fn to_node(&self) -> Result<Node> {
        let cells = (0..self.n)
            .map(|slot| {
                let c = self.cell(slot)?;
                Ok(Cell {
                    rowid: c.rowid,
                    body: c.body.to_vec(),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let children = if self.leaf {
            Vec::new()
        } else {
            (0..=self.n)
                .map(|slot| self.child(slot))
                .collect::<Result<Vec<_>>>()?
        };
        Ok(Node {
            leaf: self.leaf,
            cells,
            children,
        })
    }
}

impl<P: Pager> PagedBtree<P> {
    pub(super) fn read_page(&mut self, pg: Pgno, kind: TreeKind) -> Result<Page> {
        self.pager.read_btree_page(pg, kind)
    }
    pub(super) fn page_bound(
        &mut self,
        page: &Page,
        probe: &Probe<'_>,
        upper: bool,
    ) -> Result<usize> {
        let (mut lo, mut hi) = (0, page.n);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let order = if let Probe::Rowid(rowid) = probe {
                page.rowid(mid)?.cmp(rowid)
            } else {
                let cell = page.cell(mid)?;
                self.compare_body(cell.rowid, cell.body, probe)?
            };
            if order == Ordering::Less || (upper && order == Ordering::Equal) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        Ok(lo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paged_btree::page::set_u16;
    use crate::txn_pager::TxnPager;
    use crate::vfs::MemoryVfs;

    fn parsed_edit(before: &Page, slot: usize, remove: bool, body: Option<&[u8]>) -> Page {
        let edited = before.edit_leaf(slot, remove, body, true).unwrap().unwrap();
        let page = Page::parse(
            edited.bytes.into(),
            before.pg,
            before.kind,
            before.image.len(),
            before.usable,
            2,
        )
        .unwrap();
        assert_eq!(
            (page.n, page.top, page.free),
            (edited.layout.n, edited.layout.top, edited.layout.free)
        );
        assert_eq!(&page.image[..page.h], &before.image[..before.h]);
        assert_eq!(&page.image[page.usable..], &before.image[before.usable..]);
        page
    }

    fn body(kind: TreeKind, rowid: i64, size: usize) -> Vec<u8> {
        let mut key = Vec::new();
        if kind == TreeKind::Table {
            record::put_varint(rowid as u64, &mut key);
        }
        let mut body = vec![(size - 1 - key.len()) as u8];
        body.extend(key);
        body.resize(size, 42);
        body
    }

    fn coalescing_page(pg: Pgno, kind: TreeKind, size: usize, reserved: usize) -> Page {
        let h = if pg == 1 { 100 } else { 0 };
        let usable = size - reserved;
        let top = usable - 40;
        let mut bytes = vec![0; size];
        bytes[..h].fill(0xab);
        bytes[usable..].fill(0xcd);
        bytes[h] = if kind == TreeKind::Table { 13 } else { 10 };
        set_u16(&mut bytes, h + 1, top + 9);
        set_u16(&mut bytes, h + 3, 3);
        set_u16(&mut bytes, h + 5, top);
        bytes[h + 7] = 6;
        for (slot, offset) in [0, 16, 32].into_iter().enumerate() {
            set_u16(&mut bytes, h + 8 + 2 * slot, top + offset);
            bytes[top + offset..top + offset + 8].copy_from_slice(&body(kind, slot as i64 + 1, 8));
        }
        // cell, 1 fragment, block, 2 fragments, cell, 3 fragments, block, cell.
        set_u16(&mut bytes, top + 9, top + 27);
        set_u16(&mut bytes, top + 11, 5);
        set_u16(&mut bytes, top + 29, 5);
        Page::parse(bytes.into(), pg, kind, size, usable, 2).unwrap()
    }

    #[test]
    fn leaf_coalescing_defragmentation_and_empty_page_sentinel() {
        for (size, reserved) in [(512, 0), (512, 32), (4096, 32), (65536, 0), (65536, 32)] {
            for pg in [1, 2] {
                for kind in [TreeKind::Table, TreeKind::Index] {
                    let before = coalescing_page(pg, kind, size, reserved);
                    let top = before.top;
                    let after = parsed_edit(&before, 1, true, None);
                    assert_eq!(after.image[after.h + 7], 1);
                    assert_eq!(u16_at(&after.image, top + 11).unwrap(), 23);
                    let after = parsed_edit(&after, 0, true, None);
                    assert_eq!(after.top, top + 32);
                    assert_eq!(after.image[after.h + 7], 0);
                    assert_eq!(u16_at(&after.image, after.h + 1).unwrap(), 0);
                    let after = parsed_edit(&after, 0, true, None);
                    assert_eq!((after.n, after.top), (0, size - reserved));
                    assert_eq!(
                        u16_at(&after.image, after.h + 5).unwrap(),
                        (size - reserved) & 0xffff
                    );

                    // Fill a page with 60-byte cells, then make two separate
                    // holes too small for an 80-byte replacement. Defragment
                    // during replacement, when the serialized nCell is stale.
                    let mut bytes = before.image.to_vec();
                    let h = before.h;
                    bytes[h..before.usable].fill(0);
                    bytes[h] = if kind == TreeKind::Table { 13 } else { 10 };
                    let n = (before.usable - before.header) / 62;
                    set_u16(&mut bytes, h + 3, n);
                    set_u16(&mut bytes, h + 5, before.usable - n * 60);
                    for slot in 0..n {
                        let at = before.usable - (slot + 1) * 60;
                        set_u16(&mut bytes, before.header + 2 * slot, at);
                        bytes[at..at + 60].copy_from_slice(&body(kind, slot as i64 + 1, 60));
                    }
                    let dense =
                        Page::parse(bytes.into(), pg, kind, size, before.usable, 2).unwrap();
                    let hole = parsed_edit(&dense, 2, true, None);
                    assert_ne!(u16_at(&hole.image, h + 1).unwrap(), 0);
                    let packed = parsed_edit(&hole, 0, true, Some(&body(kind, 1, 80)));
                    assert_eq!(u16_at(&packed.image, h + 1).unwrap(), 0);
                    assert_eq!(packed.image[h + 7], 0);
                    assert_eq!(packed.top - packed.header - packed.n * 2, packed.free);
                }
            }
        }
    }

    #[test]
    fn corrupt_fragment_counts_bounds_freeblocks_and_overlaps_still_fail() {
        for pg in [1, 2] {
            let page = coalescing_page(pg, TreeKind::Table, 512, 32);
            for variant in 0..11 {
                let mut bytes = page.image.to_vec();
                match variant {
                    0 => bytes[page.h + 7] -= 1,
                    1 => bytes[page.h + 7] += 1,
                    2 => bytes[page.h + 7] = 61,
                    3 => set_u16(&mut bytes, page.h + 5, page.header + page.n * 2 - 1),
                    4 => set_u16(&mut bytes, page.h + 5, 0), // sentinel invalid for 480 usable bytes
                    5 => set_u16(&mut bytes, page.header, page.top - 1),
                    6 => set_u16(&mut bytes, page.header, page.usable - 3),
                    7 => set_u16(&mut bytes, page.top + 11, 3), // block shorter than its header
                    8 => set_u16(&mut bytes, page.top + 9, page.top + 9), // cycle
                    9 => set_u16(&mut bytes, page.top + 29, 14), // crosses usable end
                    _ => set_u16(&mut bytes, page.top + 11, 8), // overlaps middle cell
                }
                assert_eq!(
                    Page::parse(bytes.into(), pg, TreeKind::Table, 512, 480, 2)
                        .err()
                        .unwrap()
                        .code,
                    ResultCode::Corrupt,
                    "variant {variant}"
                );
            }
        }
    }

    #[test]
    fn adjacent_fragments_after_freeblock_reuse_are_counted_together() {
        // Reproduce both reported errors: a middle run used to be "unlinked
        // free space", while the same run at the page end was a "mismatch".
        for pg in [1, 2] {
            for kind in [TreeKind::Table, TreeKind::Index] {
                for trailing in [false, true] {
                    let h = if pg == 1 { 100 } else { 0 };
                    let mut bytes = vec![0; 512];
                    bytes[h] = if kind == TreeKind::Table { 13 } else { 10 };
                    set_u16(&mut bytes, h + 1, 496);
                    set_u16(&mut bytes, h + 3, if trailing { 1 } else { 2 });
                    set_u16(&mut bytes, h + 5, 492);
                    bytes[h + 7] = 2;
                    set_u16(&mut bytes, h + 8, 492);
                    bytes[493] = 1; // First table rowid (zero-length payload).
                    let end = if trailing { 512 } else { 508 };
                    set_u16(&mut bytes, 498, end - 496 - 2);
                    if !trailing {
                        set_u16(&mut bytes, h + 10, 508);
                        bytes[509] = 3;
                    }
                    let before = Page::parse(bytes.into(), pg, kind, 512, 512, 2).unwrap();
                    // Allocate from the front, leaving two more fragment bytes
                    // next to the two already beyond the freeblock.
                    let size = end - 496 - 4;
                    let mut body = vec![0; size];
                    body[0] = (size - if kind == TreeKind::Table { 2 } else { 1 }) as u8;
                    if kind == TreeKind::Table {
                        body[1] = 2;
                    }
                    let edited = before
                        .edit_leaf(1, false, Some(&body), true)
                        .unwrap()
                        .unwrap();
                    assert_eq!(edited.bytes[h + 7], 4);
                    for wrong_count in [3, 5, 61] {
                        let mut bytes = edited.bytes.clone();
                        bytes[h + 7] = wrong_count;
                        assert!(Page::parse(bytes.into(), pg, kind, 512, 512, 2).is_err());
                    }
                    let after = Page::parse(edited.bytes.into(), pg, kind, 512, 512, 2).unwrap();
                    assert_eq!(after.free, edited.layout.free);
                    assert_eq!(after.top, edited.layout.top);
                    assert_eq!(after.n, edited.layout.n);
                    // Free the replacement: coalescing must preserve the total
                    // even when the neighbouring run is longer than three.
                    let deleted = after.edit_leaf(1, true, None, true).unwrap().unwrap();
                    let parsed = Page::parse(deleted.bytes.into(), pg, kind, 512, 512, 2).unwrap();
                    assert_eq!(parsed.free, deleted.layout.free);
                }
            }
        }
    }

    #[test]
    fn leaf_edits_keep_other_cells_in_place_and_reuse_freeblocks() {
        for kind in [TreeKind::Table, TreeKind::Index] {
            let mut b =
                PagedBtree::new(TxnPager::open(MemoryVfs::new(), "db", true, 512, 0, 0).unwrap());
            b.begin_write().unwrap();
            let root = b.create_tree(kind).unwrap();
            let mut c = if kind == TreeKind::Table {
                b.table_cursor(root)
            } else {
                b.index_cursor(root, &KeySpec::default())
            }
            .unwrap();
            let insert = |b: &mut PagedBtree<TxnPager<MemoryVfs>>, c: &mut PagedCursor, id| {
                if kind == TreeKind::Table {
                    b.table_insert(c, id, &[42; 50])
                } else {
                    b.index_insert(c, &[], id)
                }
                .unwrap();
            };
            insert(&mut b, &mut c, 10);
            insert(&mut b, &mut c, 30);
            let before = b.read_page(root, kind).unwrap();
            let last = before.cell(1).unwrap().start;
            insert(&mut b, &mut c, 20);
            let after = b.read_page(root, kind).unwrap();
            let middle = after.cell(1).unwrap().start;
            assert_eq!(
                after.cell(2).unwrap().start,
                last,
                "inserting a cell must not repack its neighbours"
            );
            b.delete(&mut c).unwrap();
            let after = b.read_page(root, kind).unwrap();
            assert_eq!(after.cell(1).unwrap().start, last);
            insert(&mut b, &mut c, 25);
            let after = b.read_page(root, kind).unwrap();
            assert_eq!(after.cell(1).unwrap().start, middle);
            assert_eq!(after.cell(2).unwrap().start, last);
            assert!(b.integrity_check(&[1, root], 10).unwrap().is_empty());
        }
    }
}
