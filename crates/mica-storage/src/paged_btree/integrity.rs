//! Diagnostic walks deliberately do not interpret index records as `(key, rowid)`.
//! WITHOUT ROWID tables use the same physical pages with a different record layout.
use super::super::{
    cursor::Frame,
    view::{Layout, Page},
};
use super::*;

/// A read-only physical position used by integrity checking. It retains only the
/// root-to-record path. Any write/transaction boundary invalidates the position;
/// unlike a normal B-tree cursor it never re-seeks a logical bookmark.
pub struct IntegrityCursor {
    path: Path,
    kind: TreeKind,
    generation: Rc<()>,
    remaining: u64,
}

impl<P: Pager> PagedBtree<P> {
    fn integrity_page(&mut self, pg: Pgno, kind: TreeKind) -> Result<Page> {
        // btreeInitPage (72292-72335) only decodes the header. The separate
        // physical pass reports cell/free-space defects; ordinary diagnostic
        // cursor access must not invent a second failure for those defects.
        if pg == pending_byte_page(self.pager.page_size()) {
            return Err(corrupt("reserved page"));
        }
        let image = self.pager.read(pg)?;
        let h = if pg == 1 { 100 } else { 0 };
        let leaf = match (kind, image.get(h)) {
            (TreeKind::Table, Some(13)) | (TreeKind::Index, Some(10)) => true,
            (TreeKind::Table, Some(5)) | (TreeKind::Index, Some(2)) => false,
            _ => return Err(corrupt("inconsistent B-tree page kind")),
        };
        let n = u16_at(&image, h + 3)?;
        if n > (self.pager.page_size() - 8) / 6 {
            return Err(corrupt("invalid cell count"));
        }
        Ok(Page {
            image,
            pg,
            layout: Layout {
                kind,
                leaf,
                n,
                h,
                header: h + if leaf { 8 } else { 12 },
                top: 0,
                usable: self.pager.usable_size(),
                free: 0,
            },
        })
    }

    fn integrity_descend(&mut self, path: &mut Path, mut pg: Pgno, kind: TreeKind) -> Result<()> {
        loop {
            if path.len() >= 64 || path.iter().any(|f| f.pg == pg) {
                return Err(corrupt("B-tree cycle or excessive depth"));
            }
            let node = self.integrity_page(pg, kind)?;
            node.validate_position(path.is_empty())?;
            let child = if node.leaf {
                None
            } else {
                Some(node.diagnostic_child(0)?)
            };
            let empty = node.n == 0 && node.leaf;
            path.push(Frame { pg, node, slot: 0 });
            if let Some(child) = child {
                pg = child;
            } else {
                if empty {
                    path.clear();
                }
                return Ok(());
            }
        }
    }

    /// Starts a streaming scan without imposing the ordinary index rowid suffix.
    /// `kind` comes from the schema, so a mismatched root is corruption.
    pub fn integrity_first(&mut self, root: Pgno, kind: TreeKind) -> Result<IntegrityCursor> {
        self.require_txn()?;
        let count = self.pager.page_count()?;
        if root == 0 || (root > count && !(root == 1 && count == 0)) {
            return Err(corrupt("invalid root page"));
        }
        let mut path = Path::new();
        if count != 0 {
            self.integrity_descend(&mut path, root, kind)?;
        }
        Ok(IntegrityCursor {
            path,
            kind,
            generation: Rc::clone(&self.pager.generation),
            remaining: u64::from(count) * self.pager.usable_size() as u64 / 4,
        })
    }

    /// Seeks an exact complete index key. The caller compares the encoded record
    /// using the schema's key layout, collations and database encoding. Including
    /// the primary-key suffix avoids rescanning duplicate prefixes for every row.
    pub fn integrity_seek(
        &mut self,
        root: Pgno,
        mut compare: impl FnMut(&[u8]) -> Result<Ordering>,
    ) -> Result<IntegrityCursor> {
        self.require_txn()?;
        let mut path = Path::new();
        let mut pg = root;
        loop {
            if path.len() >= 64 || path.iter().any(|f| f.pg == pg) {
                return Err(corrupt("B-tree cycle or excessive depth"));
            }
            let node = self.integrity_page(pg, TreeKind::Index)?;
            node.validate_position(path.is_empty())?;
            let mut lo = 0;
            let mut hi = node.n;
            let mut found = false;
            while lo < hi {
                // sqlite3BtreeIndexMoveto, sqlite3.c:76100-76102.
                let mid = lo + (hi - lo - 1) / 2;
                let cell = node.diagnostic_cell(mid)?;
                let bytes = self.cell_payload(cell.body, TreeKind::Index, &mut Vec::new())?;
                match compare(&bytes)? {
                    Ordering::Less => lo = mid + 1,
                    Ordering::Greater => hi = mid,
                    Ordering::Equal => {
                        lo = mid;
                        found = true;
                        break;
                    }
                }
            }
            let leaf = node.leaf;
            let child = if !found && !leaf {
                Some(node.diagnostic_child(lo)?)
            } else {
                None
            };
            path.push(Frame { pg, node, slot: lo });
            if found {
                break;
            }
            if let Some(child) = child {
                pg = child;
            } else {
                path.clear();
                break;
            }
        }
        Ok(IntegrityCursor {
            path,
            kind: TreeKind::Index,
            generation: Rc::clone(&self.pager.generation),
            remaining: u64::from(self.pager.page_count()?) * self.pager.usable_size() as u64 / 4,
        })
    }

    /// Copies only the current record, with the rowid for a rowid-table scan.
    /// Index payloads remain opaque; the returned rowid is zero for those trees.
    pub fn integrity_record(&mut self, cursor: &IntegrityCursor) -> Result<Option<(i64, Vec<u8>)>> {
        self.integrity_position(cursor)?;
        let Some(frame) = cursor.path.last() else {
            return Ok(None);
        };
        let cell = frame.node.diagnostic_cell(frame.slot)?;
        let bytes = self.cell_payload(cell.body, cursor.kind, &mut Vec::new())?;
        Ok(Some((cell.rowid, bytes.into_owned())))
    }

    /// Advances without decoding or retaining a record. Work is bounded by the
    /// file's maximum possible cell count, even for multiply-linked corrupt trees.
    pub fn integrity_next(&mut self, cursor: &mut IntegrityCursor) -> Result<bool> {
        self.integrity_position(cursor)?;
        if cursor.path.is_empty() {
            return Ok(false);
        }
        cursor.remaining = cursor
            .remaining
            .checked_sub(1)
            .ok_or_else(|| corrupt("B-tree traversal exceeds file size"))?;
        let frame = cursor
            .path
            .last_mut()
            .ok_or_else(|| corrupt("missing cursor frame"))?;
        if !frame.node.leaf {
            frame.slot += 1;
            let pg = frame.node.diagnostic_child(frame.slot)?;
            self.integrity_descend(&mut cursor.path, pg, cursor.kind)?;
        } else if frame.slot + 1 < frame.node.n {
            frame.slot += 1;
        } else {
            cursor.path.pop();
            while let Some(parent) = cursor.path.last_mut() {
                if parent.slot < parent.node.n {
                    if cursor.kind == TreeKind::Table {
                        parent.slot += 1;
                        let pg = parent.node.diagnostic_child(parent.slot)?;
                        self.integrity_descend(&mut cursor.path, pg, cursor.kind)?;
                    }
                    break;
                }
                cursor.path.pop();
            }
        }
        Ok(!cursor.path.is_empty())
    }

    fn integrity_position(&self, cursor: &IntegrityCursor) -> Result<()> {
        self.require_txn()?;
        if Rc::ptr_eq(&cursor.generation, &self.pager.generation) {
            Ok(())
        } else {
            Err(misuse("integrity cursor invalidated"))
        }
    }

    /// Counts physical records without copying their payloads, like OP_Count.
    pub fn integrity_count(&mut self, root: Pgno, kind: TreeKind) -> Result<u64> {
        let mut cursor = self.integrity_first(root, kind)?;
        let mut n = u64::from(!cursor.path.is_empty());
        while self.integrity_next(&mut cursor)? {
            n += 1;
        }
        Ok(n)
    }

    /// Checks selected roots without global page accounting. A schema-table
    /// check also visits the freelist (sqlite3BtreeIntegrityCheck, 81105-81112).
    pub fn integrity_check_partial(
        &mut self,
        roots: &[Pgno],
        max_errors: usize,
    ) -> Result<Vec<String>> {
        self.physical_integrity(roots, max_errors, true)
    }

    pub(super) fn physical_integrity(
        &mut self,
        roots: &[Pgno],
        max_errors: usize,
        partial: bool,
    ) -> Result<Vec<String>> {
        self.require_txn()?;
        let count = self.pager.page_count()?;
        if count == 0 || max_errors == 0 {
            return Ok(Vec::new());
        }
        let header = self.pager.read(1)?;
        let mut check = Check {
            errors: Vec::new(),
            limit: max_errors,
            used: vec![0; count as usize / 8 + 1],
            count,
            usable: self.pager.usable_size(),
            pending: pending_byte_page(self.pager.page_size()),
            auto_vacuum: u32_at(&header, 52)? != 0,
        };
        if check.pending <= count {
            check.reference(check.pending, "");
        }
        // sqlite3BtreeIntegrityCheck, sqlite3.c:81139-81238: freelist, header,
        // roots in caller order, then unused pages. Index payloads are opaque.
        if !partial || roots.contains(&1) {
            self.check_list(
                &mut check,
                u32_at(&header, 32)?,
                u32_at(&header, 36)?,
                true,
                "Freelist: ",
            )?;
        }
        if !partial {
            if check.auto_vacuum {
                let largest = roots.iter().copied().max().unwrap_or(1).max(1);
                let stored = u32_at(&header, 52)?;
                if largest != stored {
                    check.error(format!(
                        "max rootpage ({largest}) disagrees with header ({stored})"
                    ));
                }
            } else if u32_at(&header, 64)? != 0 {
                check.error("incremental_vacuum enabled with a max rootpage of zero".into());
            }
        }
        // Diagnostics historically includes page 1 when the caller omits it.
        // Explicit roots keep their order and duplicates: aliases are corruption.
        for root in roots
            .iter()
            .copied()
            .chain((!partial && !roots.contains(&1)).then_some(1))
        {
            if check.full() {
                break;
            }
            if root == 0 {
                continue;
            }
            if check.auto_vacuum && root > 1 && !partial {
                self.check_ptrmap(&mut check, root, 1, 0, "")?;
            }
            self.check_tree(&mut check, root, root, i64::MAX, 0, "")?;
        }
        if !partial {
            for pg in 1..=count {
                if check.full() {
                    break;
                }
                let ptrmap = check.auto_vacuum && check.ptrmap_page(pg) == pg;
                if !check.referenced(pg) && !ptrmap {
                    check.error(format!("Page {pg}: never used"));
                }
                if check.referenced(pg) && ptrmap {
                    check.error(format!("Page {pg}: pointer map referenced"));
                }
            }
        }
        Ok(check.errors)
    }

    fn check_ptrmap(
        &mut self,
        check: &mut Check,
        child: Pgno,
        kind: u8,
        parent: Pgno,
        prefix: &str,
    ) -> Result<()> {
        if !check.auto_vacuum || check.full() {
            return Ok(());
        }
        let actual = (|| {
            let pg = check.ptrmap_page(child);
            let at = child
                .checked_sub(pg)
                .and_then(|n| n.checked_sub(1))
                .map(|n| n as usize * 5)
                .ok_or_else(|| corrupt("invalid pointer map key"))?;
            let page = self.pager.read(pg)?;
            let t = *page
                .get(at)
                .filter(|t| (1..=5).contains(*t))
                .ok_or_else(|| corrupt("invalid pointer map key"))?;
            Ok::<_, mica_types::Error>((t, u32_at(&page, at + 1)?))
        })();
        match actual {
            Ok((t, p)) if t != kind || p != parent => check.error(format!(
                "{prefix}Bad ptr map entry key={child} expected=({kind},{parent}) got=({t},{p})"
            )),
            Ok(_) => {}
            Err(e) if matches!(e.code, ResultCode::Corrupt | ResultCode::Misuse) => {
                check.error(format!("{prefix}Failed to read ptrmap key={child}"))
            }
            Err(e) => return Err(e),
        }
        Ok(())
    }

    fn check_list(
        &mut self,
        check: &mut Check,
        mut pg: Pgno,
        expected: u32,
        free: bool,
        prefix: &str,
    ) -> Result<()> {
        // checkList, sqlite3.c:80667-80741. Unsigned subtraction matches SQLite's
        // reported count even when damaged lists are longer than the header says.
        let start_errors = check.errors.len();
        let mut remaining = expected;
        while pg != 0 && !check.full() {
            if !check.reference(pg, prefix) {
                break;
            }
            remaining = remaining.wrapping_sub(1);
            let page = self.pager.read(pg)?;
            if free {
                self.check_ptrmap(check, pg, 2, 0, prefix)?;
                let n = u32_at(&page, 4)?;
                if n as usize > check.usable / 4 - 2 {
                    check.error(format!("{prefix}freelist leaf count too big on page {pg}"));
                    remaining = remaining.wrapping_sub(1);
                } else {
                    for i in 0..n {
                        let child = u32_at(&page, 8 + i as usize * 4)?;
                        self.check_ptrmap(check, child, 2, 0, prefix)?;
                        check.reference(child, prefix);
                    }
                    remaining = remaining.wrapping_sub(n);
                }
            } else if remaining > 0 {
                self.check_ptrmap(check, u32_at(&page, 0)?, 4, pg, prefix)?;
            }
            pg = u32_at(&page, 0)?;
        }
        if remaining != 0 && start_errors == check.errors.len() {
            let label = if free { "size" } else { "overflow list length" };
            check.error(format!(
                "{prefix}{label} is {} but should be {expected}",
                expected.wrapping_sub(remaining)
            ));
        }
        Ok(())
    }

    fn check_tree(
        &mut self,
        check: &mut Check,
        root: Pgno,
        pg: Pgno,
        mut maximum: i64,
        level: usize,
        parent_prefix: &str,
    ) -> Result<(i64, i32)> {
        // checkTreePage, sqlite3.c:80802-81064. Visit the rightmost child first,
        // then cells backwards; payloads and previous rows are never collected.
        if check.full() || pg == 0 {
            return Ok((maximum, 0));
        }
        if !check.reference(pg, parent_prefix) {
            return Ok((maximum, 0));
        }
        let prefix = format!("Tree {root} page {pg}: ");
        if level >= 64 {
            check.error(format!("{prefix}B-tree depth exceeds limit"));
            return Ok((maximum, 0));
        }
        let image = self.pager.read(pg)?;
        let h = if pg == 1 { 100 } else { 0 };
        let shape = (|| {
            let (kind, leaf) = match image.get(h) {
                Some(5) => (TreeKind::Table, false),
                Some(13) => (TreeKind::Table, true),
                Some(2) => (TreeKind::Index, false),
                Some(10) => (TreeKind::Index, true),
                _ => return Err(corrupt("page type")),
            };
            let n = u16_at(&image, h + 3)?;
            let header = h + if leaf { 8 } else { 12 };
            let top = match u16_at(&image, h + 5)? {
                0 => 65536,
                n => n,
            };
            if n > (self.pager.page_size() - 8) / 6 {
                return Err(corrupt("page header"));
            }
            Ok(Page {
                image: Rc::clone(&image),
                pg,
                layout: Layout {
                    kind,
                    leaf,
                    n,
                    h,
                    header,
                    top,
                    usable: check.usable,
                    free: 0,
                },
            })
        })();
        let page = match shape {
            Ok(p) => p,
            Err(_) => {
                check.error(format!("{prefix}btreeInitPage() returns error code 11"));
                return Ok((maximum, 0));
            }
        };
        let mut regions = Vec::with_capacity(page.n);
        let mut free = u16_at(&image, h + 1)?;
        let mut free_bytes = 0;
        let mut free_ok =
            image.get(h + 7).is_some_and(|n| *n <= 60) && page.header + page.n * 2 <= page.top;
        while free != 0 && free_ok {
            if free < page.header + page.n * 2 || free > check.usable.saturating_sub(4) {
                free_ok = false;
                break;
            }
            let next = u16_at(&image, free)?;
            let size = u16_at(&image, free + 2)?;
            if size < 4 || free + size > check.usable || (next != 0 && next < free + size + 4) {
                free_ok = false;
                break;
            }
            regions.push((free, free + size));
            free_bytes += size;
            free = next;
        }
        if !free_ok
            || free_bytes + usize::from(image[h + 7]) + page.top - page.header - page.n * 2
                > check.usable - page.header
        {
            check.error(format!("{prefix}free space corruption"));
            return Ok((maximum, 0));
        }
        let mut depth = -1;
        let mut equal = true;
        if !page.leaf {
            let child = page.child(page.n)?;
            let pfx = format!("Tree {root} page {pg} right child: ");
            self.check_ptrmap(check, child, 5, pg, &pfx)?;
            (maximum, depth) = self.check_tree(check, root, child, maximum, level + 1, &pfx)?;
            equal = false;
        }
        let mut coverage = true;
        for slot in (0..page.n).rev() {
            if check.full() {
                break;
            }
            let pfx = format!("Tree {root} page {pg} cell {slot}: ");
            let at = u16_at(&image, page.header + slot * 2)?;
            if at < page.top || at > check.usable.saturating_sub(4) {
                check.error(format!(
                    "{pfx}Offset {at} out of range {}..{}",
                    page.top,
                    check.usable - 4
                ));
                coverage = false;
                continue;
            }
            let cell = match page.cell(slot) {
                Ok(c) => c,
                Err(_) => {
                    check.error(format!("{pfx}Extends off end of page"));
                    coverage = false;
                    continue;
                }
            };
            regions.push((cell.start, cell.start + cell.size));
            if page.kind == TreeKind::Table {
                if cell.rowid > maximum || (!equal && cell.rowid == maximum) {
                    check.error(format!("{pfx}Rowid {} out of order", cell.rowid));
                }
                maximum = cell.rowid;
                equal = false;
            }
            let local = local_size(check.usable, page.kind, cell.length);
            if cell.length > local {
                let pages = (cell.length - local).div_ceil(check.usable - 4) as u32;
                let first = u32_at(cell.body, cell.body.len() - 4)?;
                self.check_ptrmap(check, first, 3, pg, &pfx)?;
                self.check_list(check, first, pages, false, &pfx)?;
            }
            if !page.leaf {
                let child = page.child(slot)?;
                self.check_ptrmap(check, child, 5, pg, &pfx)?;
                let (min, d) = self.check_tree(check, root, child, maximum, level + 1, &pfx)?;
                maximum = min;
                equal = false;
                if d != depth {
                    check.error(format!("{pfx}Child page depth differs"));
                    depth = d;
                }
            }
        }
        if coverage && !check.full() {
            regions.sort_unstable();
            let mut previous = page.top;
            let mut fragments = 0;
            let mut overlap = false;
            for (start, end) in regions {
                if start < previous {
                    check.error(format!("Multiple uses for byte {start} of page {pg}"));
                    overlap = true;
                    break;
                }
                fragments += start - previous;
                previous = end;
            }
            fragments += check.usable.saturating_sub(previous);
            if !overlap && fragments != usize::from(image[h + 7]) {
                check.error(format!(
                    "Fragmentation of {fragments} bytes reported as {} on page {pg}",
                    image[h + 7]
                ));
            }
        }
        Ok((maximum, depth + 1))
    }
}

struct Check {
    errors: Vec<String>,
    limit: usize,
    used: Vec<u8>,
    count: Pgno,
    usable: usize,
    pending: Pgno,
    auto_vacuum: bool,
}
impl Check {
    fn full(&self) -> bool {
        self.errors.len() >= self.limit
    }
    fn error(&mut self, message: String) {
        if !self.full() {
            self.errors.push(message);
        }
    }
    fn referenced(&self, pg: Pgno) -> bool {
        self.used
            .get(pg as usize / 8)
            .is_some_and(|b| b & (1 << (pg & 7)) != 0)
    }
    fn reference(&mut self, pg: Pgno, prefix: &str) -> bool {
        if pg == 0 || pg > self.count {
            self.error(format!("{prefix}invalid page number {pg}"));
            return false;
        }
        if self.referenced(pg) {
            self.error(format!("{prefix}2nd reference to page {pg}"));
            return false;
        }
        if let Some(byte) = self.used.get_mut(pg as usize / 8) {
            *byte |= 1 << (pg & 7);
        }
        true
    }
    fn ptrmap_page(&self, pg: Pgno) -> Pgno {
        if pg < 2 {
            return 0;
        }
        let stride = self.usable as u32 / 5 + 1;
        let map = (pg - 2) / stride * stride + 2;
        if map == self.pending { map + 1 } else { map }
    }
}
