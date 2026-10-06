//! Page-local search and balancing. Table dividers bound the left subtree;
//! index dividers own records (SQLite fileformat2 §1.6, sqlite3.c:78203).
use super::page::{local_size, varint};
use super::*;
use crate::record::put_varint;
use std::borrow::Cow;
use std::collections::BTreeSet;

#[derive(Clone)]
pub(super) struct Cell {
    pub rowid: i64,
    pub body: Vec<u8>,
}
impl Cell {
    fn divider(rowid: i64) -> Self {
        let mut body = Vec::new();
        put_varint(rowid as u64, &mut body);
        Self { rowid, body }
    }
    fn cost(&self, leaf: bool) -> usize {
        (self.body.len() + if leaf { 0 } else { 4 }).max(4) + 2
    }
}
#[derive(Clone)]
pub(super) struct Node {
    pub leaf: bool,
    pub cells: Vec<Cell>,
    pub children: Vec<Pgno>,
}
impl Node {
    fn bytes(&self) -> usize {
        (if self.leaf { 8 } else { 12 })
            + self.cells.iter().map(|c| c.cost(self.leaf)).sum::<usize>()
    }
    fn fits(&self, pg: Pgno, usable: usize) -> bool {
        self.bytes() + if pg == 1 { 100 } else { 0 } <= usable
    }
}
struct Frame {
    pg: Pgno,
    node: Node,
    slot: usize,
    changed: bool,
}
struct Location {
    path: Vec<Frame>,
    pg: Pgno,
    node: Node,
    slot: usize,
    found: bool,
}
pub(super) enum Probe<'a> {
    Rowid(i64),
    Full(&'a KeySpec, &'a Bookmark),
    Prefix(&'a KeySpec, &'a [Value]),
}
impl<P: Pager> PagedBtree<P> {
    pub(super) fn read_node(&mut self, pg: Pgno, kind: TreeKind) -> Result<Node> {
        self.read_page(pg, kind)?.to_node()
    }

    pub(super) fn cell_entry(&mut self, cell: &Cell, kind: TreeKind) -> Result<Entry> {
        let mut overflow = Vec::new();
        let payload = self.cell_payload(&cell.body, kind, &mut overflow)?;
        let (rowid, key) = if kind == TreeKind::Index {
            let key = Self::decode_index(&payload)?;
            (key.rowid, key.key)
        } else {
            (cell.rowid, Vec::new())
        };
        Ok(Entry {
            rowid,
            key,
            payload: Rc::from(payload.as_ref()),
            body: Rc::from(cell.body.as_slice()),
            overflow: overflow.into(),
        })
    }
    pub(super) fn decode_index(payload: &[u8]) -> Result<Bookmark> {
        let mut key = record::decode(payload)?;
        let Some(Value::Integer(rowid)) = key.pop() else {
            return Err(corrupt("index record has no integer rowid suffix"));
        };
        Ok(Bookmark { rowid, key })
    }
    pub(super) fn cell_payload<'a>(
        &mut self,
        p: &'a [u8],
        kind: TreeKind,
        overflow: &mut Vec<Pgno>,
    ) -> Result<Cow<'a, [u8]>> {
        let mut pos = 0;
        let length = varint(p, &mut pos)?;
        let u = self.pager.usable_size();
        let count = self.pager.page_count()?;
        if length > 0x7fff_ffff || length > u64::from(count) * u as u64 {
            return Err(corrupt("payload length exceeds database"));
        }
        let length = length as usize;
        if kind == TreeKind::Table {
            varint(p, &mut pos)?;
        }
        let local = local_size(u, kind, length);
        let bytes = p
            .get(pos..pos + local)
            .ok_or_else(|| corrupt("short cell payload"))?;
        if local == length {
            return Ok(Cow::Borrowed(bytes));
        }
        let mut payload = Vec::new();
        payload
            .try_reserve_exact(length)
            .map_err(|_| mica_types::Error::new(ResultCode::NoMem, "record allocation failed"))?;
        payload.extend_from_slice(bytes);
        let mut next = u32_at(p, pos + local)?;
        let mut seen = BTreeSet::new();
        while payload.len() < length {
            if next < 2 || next > count || !seen.insert(next) {
                return Err(corrupt("overflow cycle or missing page"));
            }
            let page = self.pager.read(next)?;
            let take = (length - payload.len()).min(u - 4);
            payload.extend_from_slice(
                page.get(4..4 + take)
                    .ok_or_else(|| corrupt("short overflow page"))?,
            );
            overflow.push(next);
            next = u32_at(&page, 0)?;
        }
        if next != 0 {
            return Err(corrupt("overflow chain longer than payload"));
        }
        Ok(Cow::Owned(payload))
    }
    pub(super) fn compare_body(
        &mut self,
        rowid: i64,
        body: &[u8],
        probe: &Probe<'_>,
    ) -> Result<Ordering> {
        let (spec, key, suffix) = match probe {
            Probe::Rowid(probe) => return Ok(rowid.cmp(probe)),
            Probe::Full(spec, b) => (spec, b.key.as_slice(), Some(b.rowid)),
            Probe::Prefix(spec, key) => (spec, *key, None),
        };
        let payload = self.cell_payload(body, TreeKind::Index, &mut Vec::new())?;
        let entry = Self::decode_index(&payload)?;
        if entry.key.len() != spec.fields.len() {
            return Err(corrupt("index record arity does not match KeySpec"));
        }
        Ok(match suffix {
            Some(rowid) => spec.compare_entries(&entry.key, entry.rowid, key, rowid),
            None => spec.compare_prefix(&entry.key, key),
        })
    }
    fn locate(&mut self, root: Pgno, kind: TreeKind, probe: &Probe<'_>) -> Result<(Path, bool)> {
        let mut pg = root;
        let mut path: Path = Vec::new();
        loop {
            if path.len() >= 64 || path.iter().any(|f| f.pg == pg) {
                return Err(corrupt("B-tree cycle or excessive depth"));
            }
            let node = self.read_page(pg, kind)?;
            node.validate_position(path.is_empty())?;
            let slot = self.page_bound(&node, probe, false)?;
            let found = if slot < node.n {
                let cell = node.cell(slot)?;
                self.compare_body(cell.rowid, cell.body, probe)? == Ordering::Equal
            } else {
                false
            };
            let done = node.leaf || (kind == TreeKind::Index && found);
            let child = if done { None } else { Some(node.child(slot)?) };
            path.push(cursor::Frame { pg, node, slot });
            match child {
                Some(child) => pg = child,
                None => return Ok((path, found)),
            }
        }
    }
    fn expand_location(mut path: Path, found: bool) -> Result<Location> {
        let current = path.pop().ok_or_else(|| corrupt("missing edit position"))?;
        let path = path
            .into_iter()
            .map(|f| {
                Ok(Frame {
                    pg: f.pg,
                    node: f.node.to_node()?,
                    slot: f.slot,
                    changed: false,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Location {
            path,
            pg: current.pg,
            node: current.node.to_node()?,
            slot: current.slot,
            found,
        })
    }
    fn store_node(&mut self, pg: Pgno, kind: TreeKind, node: &Node) -> Result<()> {
        self.write_node(
            pg,
            kind,
            node.leaf,
            &node
                .cells
                .iter()
                .map(|c| c.body.clone())
                .collect::<Vec<_>>(),
            &node.children,
        )
    }
    fn split_node(&self, node: Node, kind: TreeKind) -> Result<(Vec<Node>, Vec<Cell>)> {
        let u = self.pager.usable_size();
        let leaf = node.leaf;
        let capacity = u - if leaf { 8 } else { 12 };
        let mut sums = vec![0usize];
        for c in &node.cells {
            sums.push(sums.last().copied().unwrap_or(0) + c.cost(leaf));
        }
        let n = node.cells.len();
        if leaf && kind == TreeKind::Table {
            let total = sums[n];
            let cut = (1..n)
                .filter(|&i| sums[i] <= capacity && total - sums[i] <= capacity)
                .min_by_key(|&i| sums[i].abs_diff(total - sums[i]));
            let ends = if let Some(cut) = cut {
                vec![cut, n]
            } else {
                // A large inserted cell between two small cells can require three pages.
                let mut ends = Vec::new();
                let mut start = 0;
                for i in 0..n {
                    if sums[i + 1] - sums[start] > capacity {
                        if i == start {
                            return Err(corrupt("table cell exceeds page capacity"));
                        }
                        ends.push(i);
                        start = i;
                    }
                }
                ends.push(n);
                ends
            };
            let mut nodes = Vec::new();
            let mut separators = Vec::new();
            let mut start = 0;
            for end in ends {
                if end < n {
                    separators.push(Cell::divider(node.cells[end - 1].rowid));
                }
                nodes.push(Node {
                    leaf,
                    cells: node.cells[start..end].to_vec(),
                    children: Vec::new(),
                });
                start = end;
            }
            return Ok((nodes, separators));
        }
        let pivot = (1..n.saturating_sub(1))
            .filter(|&i| sums[i] <= capacity && sums[n] - sums[i + 1] <= capacity)
            .min_by_key(|&i| sums[i].abs_diff(sums[n] - sums[i + 1]))
            .ok_or_else(|| corrupt("cannot split interior/index page"))?;
        let left = Node {
            leaf,
            cells: node.cells[..pivot].to_vec(),
            children: if leaf {
                Vec::new()
            } else {
                node.children[..pivot + 1].to_vec()
            },
        };
        let right = Node {
            leaf,
            cells: node.cells[pivot + 1..].to_vec(),
            children: if leaf {
                Vec::new()
            } else {
                node.children[pivot + 1..].to_vec()
            },
        };
        Ok((vec![left, right], vec![node.cells[pivot].clone()]))
    }
    /// balance_quick (sqlite3.c:77966-78058): the table leaf keeps every cell but the one appended
    /// after its last cell, which moves alone to a new right sibling; the divider is the leaf's
    /// new last rowid. Sequential inserts therefore leave full leaves behind, as in SQLite.
    /// `None` when the leaf without that cell still overflows `pg`.
    fn quick_split(node: &Node, pg: Pgno, usable: usize) -> Option<(Vec<Node>, Vec<Cell>)> {
        let n = node.cells.len();
        if n < 2 {
            return None;
        }
        let left = Node {
            leaf: true,
            cells: node.cells[..n - 1].to_vec(),
            children: Vec::new(),
        };
        if !left.fits(pg, usable) {
            return None;
        }
        let right = Node {
            leaf: true,
            cells: node.cells[n - 1..].to_vec(),
            children: Vec::new(),
        };
        Some((
            vec![left, right],
            vec![Cell::divider(node.cells[n - 2].rowid)],
        ))
    }
    /// `append`: the root is a table leaf that overflows because a cell was added after its last
    /// cell (see `repair`).
    fn finish_root(
        &mut self,
        root: Pgno,
        kind: TreeKind,
        mut node: Node,
        append: bool,
    ) -> Result<()> {
        let u = self.pager.usable_size();
        // SQLite balance_deeper / balance-shallower, sqlite3.c:78999, 78907.
        if !node.fits(root, u) {
            // balance() after balance_deeper, sqlite3.c:79140-79146: the copied root is the only
            // child of a parent other than page 1, so an appended cell takes balance_quick.
            let quick = (append && root != 1)
                .then(|| Self::quick_split(&node, 2, u))
                .flatten();
            let (nodes, cells) = if let Some(parts) = quick {
                parts
            } else if node.fits(2, u) {
                (vec![node], Vec::new())
            } else {
                self.split_node(node, kind)?
            };
            let mut children = Vec::new();
            for child in nodes {
                let pg = self.pager.allocate()?;
                self.store_node(pg, kind, &child)?;
                children.push(pg);
            }
            node = Node {
                leaf: false,
                cells,
                children,
            };
        }
        let mut seen = BTreeSet::new();
        while !node.leaf && node.cells.is_empty() {
            let pg = *node
                .children
                .first()
                .ok_or_else(|| corrupt("root has no child"))?;
            if pg == root || !seen.insert(pg) || seen.len() > 64 {
                return Err(corrupt("root collapse cycle"));
            }
            let child = self.read_node(pg, kind)?;
            if !child.fits(root, u) {
                break;
            } // page 1's 100-byte header can prevent collapse.
            self.pager.free(pg)?;
            node = child;
        }
        self.store_node(root, kind, &node)
    }
    /// `append`: `node` is the table leaf that just received a new cell after its last cell. Only
    /// that first level can take balance_quick (sqlite3.c:79140-79146); the levels above are
    /// split as before.
    fn repair(
        &mut self,
        mut pg: Pgno,
        kind: TreeKind,
        mut node: Node,
        mut path: Vec<Frame>,
        mut append: bool,
        insert: bool,
    ) -> Result<()> {
        let u = self.pager.usable_size();
        let mut changed = true;
        loop {
            let Some(mut parent) = path.pop() else {
                return if changed {
                    self.finish_root(pg, kind, node, append)
                } else {
                    Ok(())
                };
            };
            if changed && !node.fits(pg, u) {
                // balance_quick also needs the leaf to be its parent's rightmost child and the
                // parent not to be page 1.
                let quick =
                    (append && parent.pg != 1 && parent.slot + 1 == parent.node.children.len())
                        .then(|| Self::quick_split(&node, pg, u))
                        .flatten();
                let (nodes, separators) = match quick {
                    Some(parts) => parts,
                    None => self.split_node(node, kind)?,
                };
                let mut children = vec![pg];
                for (i, part) in nodes.iter().enumerate() {
                    let target = if i == 0 { pg } else { self.pager.allocate()? };
                    if i != 0 {
                        children.push(target);
                    }
                    self.store_node(target, kind, part)?;
                }
                parent
                    .node
                    .cells
                    .splice(parent.slot..parent.slot, separators);
                parent
                    .node
                    .children
                    .splice(parent.slot..=parent.slot, children);
                parent.changed = true;
            } else if changed
                && !insert
                && (node.cells.is_empty() || node.bytes() < u / 3)
                && parent.node.children.len() > 1
            {
                // Only an underfull page and one adjacent sibling participate.
                // SQLite uses the same 2/3 free-space trigger (sqlite3.c:79093).
                let left_slot = if parent.slot + 1 < parent.node.children.len() {
                    parent.slot
                } else {
                    parent.slot - 1
                };
                let left_pg = parent.node.children[left_slot];
                let right_pg = parent.node.children[left_slot + 1];
                let (mut left, right) = if left_pg == pg {
                    (node, self.read_node(right_pg, kind)?)
                } else {
                    (self.read_node(left_pg, kind)?, node)
                };
                if left.leaf != right.leaf || left_pg == right_pg {
                    return Err(corrupt("inconsistent sibling pages"));
                }
                if !left.leaf || kind == TreeKind::Index {
                    left.cells.push(parent.node.cells[left_slot].clone());
                }
                left.cells.extend(right.cells);
                left.children.extend(right.children);
                if left.fits(left_pg, u) {
                    self.store_node(left_pg, kind, &left)?;
                    self.pager.free(right_pg)?;
                    parent.node.cells.remove(left_slot);
                    parent.node.children.remove(left_slot + 1);
                } else {
                    let (parts, separators) = self.split_node(left, kind)?;
                    if parts.len() != 2 || separators.len() != 1 {
                        return Err(corrupt("sibling redistribution needs two pages"));
                    }
                    self.store_node(left_pg, kind, &parts[0])?;
                    self.store_node(right_pg, kind, &parts[1])?;
                    parent.node.cells[left_slot] = separators[0].clone();
                }
                parent.changed = true;
            } else if changed {
                self.store_node(pg, kind, &node)?;
                if parent.node.cells.is_empty() {
                    parent.changed = true;
                }
            }
            pg = parent.pg;
            node = parent.node;
            changed = parent.changed;
            append = false;
        }
    }
    pub(super) fn insert_cell(
        &mut self,
        root: Pgno,
        kind: TreeKind,
        probe: &Probe<'_>,
        rowid: i64,
        key: Vec<Value>,
        payload: &[u8],
    ) -> Result<()> {
        let (path, found) = self.locate(root, kind, probe)?;
        let current = path
            .last()
            .ok_or_else(|| corrupt("missing edit position"))?;
        let old = if found {
            let cell = current.node.cell(current.slot)?;
            Some(self.cell_entry(
                &Cell {
                    rowid: cell.rowid,
                    body: cell.body.to_vec(),
                },
                kind,
            )?)
        } else {
            None
        };
        if old.as_ref().is_some_and(|e| e.payload.as_ref() == payload) {
            return Ok(());
        }
        // Make the entry once: overflow allocation/freeing must not be repeated
        // if the leaf edit falls back to whole-node repair.
        let reusable = old.as_ref().map_or(&[][..], |e| e.overflow.as_ref());
        let entry = self.make_entry(kind, rowid, key, payload, reusable)?;
        if let Some(edit) =
            current
                .node
                .edit_leaf(current.slot, found, Some(&entry.body), current.pg == root)?
        {
            return self
                .pager
                .write_btree_page(current.pg, &edit.bytes, edit.layout);
        }
        let cell = Cell {
            rowid,
            body: entry.body.to_vec(),
        };
        let mut loc = Self::expand_location(path, found)?;
        if loc.found {
            loc.node.cells[loc.slot] = cell;
        } else {
            loc.node.cells.insert(loc.slot, cell);
        }
        // balance(), sqlite3.c:79140-79142: an intkey leaf whose single overflow cell sits after
        // its last cell.
        let append = kind == TreeKind::Table
            && loc.node.leaf
            && !loc.found
            && loc.slot + 1 == loc.node.cells.len();
        self.repair(loc.pg, kind, loc.node, loc.path, append, true)
    }
    pub(super) fn delete_cell(
        &mut self,
        root: Pgno,
        kind: TreeKind,
        probe: &Probe<'_>,
    ) -> Result<()> {
        let (path, found) = self.locate(root, kind, probe)?;
        if !found {
            return Err(misuse("cursor is between entries"));
        }
        let current = path
            .last()
            .ok_or_else(|| corrupt("missing edit position"))?;
        let cell = current.node.cell(current.slot)?;
        let old = self.cell_entry(
            &Cell {
                rowid: cell.rowid,
                body: cell.body.to_vec(),
            },
            kind,
        )?;
        self.free_entry(&old)?;
        if let Some(edit) = current
            .node
            .edit_leaf(current.slot, true, None, current.pg == root)?
        {
            return self
                .pager
                .write_btree_page(current.pg, &edit.bytes, edit.layout);
        }
        let mut loc = Self::expand_location(path, found)?;
        if !loc.node.leaf {
            // Index interior records move from their predecessor leaf with their
            // overflow chains intact (sqlite3.c:79865–79968, sqlite3BtreeDelete).
            let owner = loc.path.len();
            let mut pg = loc.node.children[loc.slot];
            loc.path.push(Frame {
                pg: loc.pg,
                node: loc.node,
                slot: loc.slot,
                changed: true,
            });
            loop {
                if loc.path.len() >= 64 || loc.path.iter().any(|f| f.pg == pg) {
                    return Err(corrupt("B-tree cycle or excessive depth"));
                }
                let mut node = self.read_node(pg, kind)?;
                if node.leaf {
                    let replacement = node
                        .cells
                        .pop()
                        .ok_or_else(|| corrupt("empty predecessor leaf"))?;
                    loc.path[owner].node.cells[loc.slot] = replacement;
                    return self.repair(pg, kind, node, loc.path, false, false);
                }
                let slot = node.cells.len();
                let child = node.children[slot];
                loc.path.push(Frame {
                    pg,
                    node,
                    slot,
                    changed: false,
                });
                pg = child;
            }
        }
        loc.node.cells.remove(loc.slot);
        self.repair(loc.pg, kind, loc.node, loc.path, false, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::btree::{KeyField, PageKind};
    use crate::txn_pager::TxnPager;
    use crate::vfs::MemoryVfs;
    use mica_types::Collation;

    #[test]
    fn deleting_an_index_divider_can_split_its_parent() {
        let mut b =
            PagedBtree::new(TxnPager::open(MemoryVfs::new(), "db", true, 512, 0, 0).unwrap());
        b.begin_write().unwrap();
        b.set_meta(Meta::SchemaFormat, 4).unwrap();
        let root = b.create_tree(TreeKind::Index).unwrap();
        let spec = KeySpec {
            fields: vec![KeyField {
                collation: Collation::Binary,
                descending: false,
            }],
        };
        let make = |b: &mut PagedBtree<TxnPager<MemoryVfs>>, key: String, rowid| {
            let fields = vec![Value::text(&key)];
            let mut payload = Vec::new();
            record::encode(&[fields[0].clone(), Value::Integer(rowid)], 4, &mut payload);
            let e = b
                .make_entry(TreeKind::Index, rowid, fields, &payload, &[])
                .unwrap();
            Cell {
                rowid,
                body: e.body.to_vec(),
            }
        };
        let mut node = Node {
            leaf: false,
            cells: Vec::new(),
            children: Vec::new(),
        };
        for n in 1..=35 {
            node.cells.push(make(&mut b, format!("{n:03}"), n * 3));
        }
        assert!(node.fits(root, 512));
        assert!(node.bytes() > 470);
        for n in 0..=35 {
            let pg = b.pager.allocate().unwrap();
            let cells = if n == 0 {
                // The predecessor has a much larger local body AND overflow pages.
                (0..4)
                    .map(|j| make(&mut b, format!("000{j}{}", "x".repeat(580)), 200 + j))
                    .collect()
            } else {
                vec![make(&mut b, format!("{n:03}a"), 300 + n)]
            };
            b.store_node(
                pg,
                TreeKind::Index,
                &Node {
                    leaf: true,
                    cells,
                    children: Vec::new(),
                },
            )
            .unwrap();
            node.children.push(pg);
        }
        b.store_node(root, TreeKind::Index, &node).unwrap();
        let mut c = b.index_cursor(root, &spec).unwrap();
        assert!(b.integrity_check(&[1, root], 10).unwrap().is_empty());
        assert!(
            b.seek_index(&mut c, &[Value::text("001")], SeekOp::Eq)
                .unwrap()
        );
        b.delete(&mut c).unwrap();
        assert!(!b.is_valid(&mut c).unwrap());
        assert!(b.integrity_check(&[1, root], 10).unwrap().is_empty());
        assert!(
            b.page_stats(root)
                .unwrap()
                .iter()
                .filter(|s| s.kind == PageKind::Internal)
                .count()
                > 1
        );
        // Merges must subsequently collapse all levels back into the same root.
        let mut count = 0;
        while b.first(&mut c).unwrap() {
            b.delete(&mut c).unwrap();
            assert!(b.integrity_check(&[1, root], 10).unwrap().is_empty());
            count += 1;
        }
        assert_eq!(count, 35 + 39 - 1);
        let stats = b.page_stats(root).unwrap();
        assert_eq!(stats.len(), 1);
        assert_eq!(stats[0].pgno, root);
        assert_eq!(stats[0].kind, PageKind::Leaf);
    }
}
