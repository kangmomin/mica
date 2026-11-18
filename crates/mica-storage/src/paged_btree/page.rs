use super::*;
use crate::btree::PageKind;
use crate::record::{get_varint, put_varint};
use std::collections::BTreeSet;

pub(super) fn u16_at(page: &[u8], offset: usize) -> Result<usize> {
    let b = page
        .get(offset..offset + 2)
        .ok_or_else(|| corrupt("truncated page field"))?;
    Ok(usize::from(u16::from_be_bytes([b[0], b[1]])))
}
pub(super) fn set_u16(page: &mut [u8], offset: usize, value: usize) {
    page[offset..offset + 2].copy_from_slice(&(value as u16).to_be_bytes());
}
pub(super) fn varint(page: &[u8], pos: &mut usize) -> Result<u64> {
    let (n, size) = get_varint(
        page.get(*pos..)
            .ok_or_else(|| corrupt("cell offset outside page"))?,
    )
    .ok_or_else(|| corrupt("truncated cell varint"))?;
    *pos += size;
    Ok(n)
}
pub(super) fn local_size(u: usize, kind: TreeKind, payload: usize) -> usize {
    // SQLite fileformat2 §1.6; sqlite3.c:71271–71308, 73508–73514.
    let max = if kind == TreeKind::Table {
        u - 35
    } else {
        (u - 12) * 64 / 255 - 23
    };
    if payload <= max {
        return payload;
    }
    let min = (u - 12) * 32 / 255 - 23;
    let k = min + (payload - min) % (u - 4);
    if k <= max { k } else { min }
}
pub(super) fn mark(used: &mut [bool], start: usize, len: usize) -> Result<()> {
    let end = start
        .checked_add(len)
        .ok_or_else(|| corrupt("cell length overflow"))?;
    let region = used
        .get_mut(start..end)
        .ok_or_else(|| corrupt("cell outside usable page"))?;
    if region.iter().any(|b| *b) {
        return Err(corrupt("overlapping cells or freeblocks"));
    }
    region.fill(true);
    Ok(())
}
struct Walk {
    data: Data,
    stats: Vec<PageStat>,
    seen: BTreeSet<Pgno>,
    leaf_depth: Option<usize>,
    count: Pgno,
}
struct Cell {
    child: Pgno,
    key: i64,
    entry: Option<Entry>,
}

impl<P: Pager> PagedBtree<P> {
    pub(super) fn page_kind(&mut self, pg: Pgno) -> Result<TreeKind> {
        let p = self.pager.read(pg)?;
        let offset = if pg == 1 { 100 } else { 0 };
        match p.get(offset) {
            Some(5 | 13) => Ok(TreeKind::Table),
            Some(2 | 10) => Ok(TreeKind::Index),
            _ => Err(corrupt("invalid B-tree page type")),
        }
    }
    pub(super) fn load(
        &mut self,
        root: Pgno,
        kind: TreeKind,
        spec: Option<&KeySpec>,
    ) -> Result<(Data, Vec<PageStat>)> {
        let count = self.pager.page_count()?;
        if root == 1 && count == 0 {
            return Ok((Data::default(), Vec::new()));
        }
        let mut w = Walk {
            data: Data::default(),
            stats: Vec::new(),
            seen: BTreeSet::new(),
            leaf_depth: None,
            count,
        };
        self.walk(root, kind, "/", 0, &mut w)?;
        Self::check_order(&w.data.entries, kind, spec)?;
        w.stats.sort_by(|a, b| a.path.cmp(&b.path));
        Ok((w.data, w.stats))
    }
    fn walk(
        &mut self,
        pg: Pgno,
        kind: TreeKind,
        path: &str,
        depth: usize,
        w: &mut Walk,
    ) -> Result<()> {
        // SQLite caps cursor height at BTCURSOR_MAX_DEPTH=20. A larger defensive
        // bound also accepts unusually sparse but valid input without recursion risk.
        if depth > 64 || pg == 0 || pg > w.count || !w.seen.insert(pg) {
            return Err(corrupt("B-tree cycle, alias, depth or page number"));
        }
        let page = self.pager.read(pg)?;
        let u = self.pager.usable_size();
        if page.len() != self.pager.page_size() || u < 480 || u > page.len() {
            return Err(corrupt("invalid page geometry"));
        }
        let p = &page[..u];
        let h = if pg == 1 { 100 } else { 0 };
        let flag = *p.get(h).ok_or_else(|| corrupt("missing page header"))?;
        let leaf = match (kind, flag) {
            (TreeKind::Table, 13) | (TreeKind::Index, 10) => true,
            (TreeKind::Table, 5) | (TreeKind::Index, 2) => false,
            _ => return Err(corrupt("inconsistent B-tree page kind")),
        };
        let header = h + if leaf { 8 } else { 12 };
        let n = u16_at(p, h + 3)?;
        let top = u16_at(p, h + 5)?;
        let top = if top == 0 { 65536 } else { top };
        let pointers = header + n * 2;
        if pointers > top || top > u || p[h + 7] > 60 {
            return Err(corrupt("invalid cell area or fragment count"));
        }
        if !leaf && n == 0 && pg != 1 {
            return Err(corrupt("empty interior page"));
        }
        if leaf && n == 0 && depth > 0 {
            return Err(corrupt("empty non-root leaf"));
        }
        let mut used = vec![false; u];
        let mut free = u16_at(p, h + 1)?;
        let mut freebytes = 0;
        while free != 0 {
            if free < top {
                return Err(corrupt("freeblock before content area"));
            }
            let next = u16_at(p, free)?;
            let len = u16_at(p, free + 2)?;
            if len < 4 || (next != 0 && next <= free + len + 3) {
                return Err(corrupt("invalid freeblock chain"));
            }
            mark(&mut used, free, len)?;
            freebytes += len;
            free = next;
        }
        let mut cells = Vec::new();
        let mut local_total = 0;
        let mut mx_payload = 0;
        for i in 0..n {
            let start = u16_at(p, header + 2 * i)?;
            if start < top {
                return Err(corrupt("cell points outside content area"));
            }
            let mut pos = start;
            let child = if leaf {
                0
            } else {
                let child = u32_at(p, pos)?;
                pos += 4;
                child
            };
            let body_start = pos;
            let (key, entry) = if kind == TreeKind::Table && !leaf {
                (varint(p, &mut pos)? as i64, None)
            } else {
                let length = varint(p, &mut pos)?;
                if length > 0x7fff_ffff || length > u64::from(w.count) * u as u64 {
                    return Err(corrupt("payload length exceeds database"));
                }
                let length =
                    usize::try_from(length).map_err(|_| corrupt("payload does not fit memory"))?;
                let rowid = if kind == TreeKind::Table {
                    varint(p, &mut pos)? as i64
                } else {
                    0
                };
                let local = local_size(u, kind, length);
                let end = pos
                    .checked_add(local)
                    .ok_or_else(|| corrupt("payload offset overflow"))?;
                let bytes = p
                    .get(pos..end)
                    .ok_or_else(|| corrupt("local payload crosses page end"))?;
                let mut payload = Vec::new();
                payload.try_reserve_exact(length).map_err(|_| {
                    mica_types::Error::new(ResultCode::NoMem, "record allocation failed")
                })?;
                payload.extend_from_slice(bytes);
                pos = end;
                let mut overflow = Vec::new();
                if local < length {
                    let mut next = u32_at(p, pos)?;
                    pos += 4;
                    while payload.len() < length {
                        if next == 0 || next > w.count || !w.seen.insert(next) {
                            return Err(corrupt("overflow cycle, alias or missing page"));
                        }
                        let overflow_page = self.pager.read(next)?;
                        if overflow_page.len() < u {
                            return Err(corrupt("short overflow page"));
                        }
                        let take = (length - payload.len()).min(u - 4);
                        payload.extend_from_slice(&overflow_page[4..4 + take]);
                        w.stats.push(PageStat {
                            path: format!("{path}{i:03x}+{:06x}", overflow.len()),
                            pgno: next,
                            kind: PageKind::Overflow,
                            ncell: 0,
                            payload: take as u32,
                            unused: (u - 4 - take) as u32,
                            mx_payload: 0,
                        });
                        overflow.push(next);
                        next = u32_at(&overflow_page, 0)?;
                    }
                    if next != 0 {
                        return Err(corrupt("overflow chain longer than payload"));
                    }
                }
                local_total += local;
                mx_payload = mx_payload.max(length);
                let (rowid, key) = if kind == TreeKind::Index {
                    let mut fields = record::decode(&payload)?;
                    let Some(Value::Integer(rowid)) = fields.pop() else {
                        return Err(corrupt("index record has no integer rowid suffix"));
                    };
                    (rowid, fields)
                } else {
                    (rowid, Vec::new())
                };
                (
                    rowid,
                    Some(Entry {
                        rowid,
                        key,
                        payload: payload.into(),
                        body: Rc::from(&p[body_start..pos]),
                        overflow: overflow.into(),
                    }),
                )
            };
            // sqlite3.c:71423/71460: apply minimum four-byte size AFTER the
            // child prefix is included; padding is not part of the stored body.
            mark(&mut used, start, (pos - start).max(4))?;
            cells.push(Cell { child, key, entry });
        }
        // Match checkTreePage's total coverage count (sqlite3.c:81011–81049).
        // Reusing a freeblock may join small fragments into a run >=4 bytes
        // (pageFindSlot, 71843–71855); the exact header total is the invariant.
        let fragments = used[top..].iter().filter(|&&occupied| !occupied).count();
        if fragments != usize::from(p[h + 7]) {
            return Err(corrupt("fragment accounting mismatch"));
        }
        w.data.pages.push(pg);
        w.stats.push(PageStat {
            path: path.to_owned(),
            pgno: pg,
            kind: if leaf {
                PageKind::Leaf
            } else {
                PageKind::Internal
            },
            ncell: n as u32,
            payload: local_total as u32,
            unused: (top - pointers + freebytes + usize::from(p[h + 7])) as u32,
            mx_payload: mx_payload as u32,
        });
        if leaf {
            if w.leaf_depth.is_some_and(|old| old != depth) {
                return Err(corrupt("leaves have unequal depths"));
            }
            w.leaf_depth = Some(depth);
            for cell in cells {
                w.data
                    .entries
                    .push(cell.entry.ok_or_else(|| corrupt("leaf has no entry"))?);
            }
        } else {
            let mut previous = None;
            for (i, cell) in cells.into_iter().enumerate() {
                let before = w.data.entries.len();
                self.walk(cell.child, kind, &format!("{path}{i:03x}/"), depth + 1, w)?;
                if kind == TreeKind::Table {
                    let first = w
                        .data
                        .entries
                        .get(before)
                        .ok_or_else(|| corrupt("empty table child"))?
                        .rowid;
                    let last = w
                        .data
                        .entries
                        .last()
                        .ok_or_else(|| corrupt("empty table child"))?
                        .rowid;
                    if last > cell.key
                        || previous.is_some_and(|key| first <= key || cell.key <= key)
                    {
                        return Err(corrupt("table separator violates child bounds"));
                    }
                    previous = Some(cell.key);
                } else {
                    w.data.entries.push(
                        cell.entry
                            .ok_or_else(|| corrupt("index divider has no entry"))?,
                    );
                }
            }
            let before = w.data.entries.len();
            self.walk(
                u32_at(p, h + 8)?,
                kind,
                &format!("{path}{n:03x}/"),
                depth + 1,
                w,
            )?;
            if kind == TreeKind::Table
                && previous
                    .is_some_and(|key| w.data.entries.get(before).is_none_or(|e| e.rowid <= key))
            {
                return Err(corrupt("rightmost child violates separator"));
            }
        }
        Ok(())
    }
    pub(super) fn make_entry(
        &mut self,
        kind: TreeKind,
        rowid: i64,
        key: Vec<Value>,
        payload: &[u8],
        reusable: &[Pgno],
    ) -> Result<Entry> {
        if payload.len() > 0x7fff_ffff {
            return Err(mica_types::Error::new(
                ResultCode::TooBig,
                "record is too large",
            ));
        }
        let u = self.pager.usable_size();
        let local = local_size(u, kind, payload.len());
        let mut body = Vec::new();
        put_varint(payload.len() as u64, &mut body);
        if kind == TreeKind::Table {
            put_varint(rowid as u64, &mut body);
        }
        body.extend_from_slice(&payload[..local]);
        let count = (payload.len() - local).div_ceil(u - 4);
        let mut overflow = reusable.iter().take(count).copied().collect::<Vec<_>>();
        while overflow.len() < count {
            overflow.push(self.pager.allocate()?);
        }
        for (i, chunk) in payload[local..].chunks(u - 4).enumerate() {
            let mut p = vec![0; self.pager.page_size()];
            set_u32(&mut p, 0, overflow.get(i + 1).copied().unwrap_or(0));
            p[4..4 + chunk.len()].copy_from_slice(chunk);
            self.pager.write(overflow[i], &p)?;
        }
        for &pg in reusable.iter().skip(count) {
            self.pager.free(pg)?;
        }
        if let Some(first) = overflow.first() {
            body.extend_from_slice(&first.to_be_bytes());
        }
        Ok(Entry {
            rowid,
            key,
            payload: payload.into(),
            body: body.into(),
            overflow: overflow.into(),
        })
    }
    pub(super) fn write_node(
        &mut self,
        pg: Pgno,
        kind: TreeKind,
        leaf: bool,
        bodies: &[Vec<u8>],
        children: &[Pgno],
    ) -> Result<()> {
        let u = self.pager.usable_size();
        let h = if pg == 1 { 100 } else { 0 };
        let header = h + if leaf { 8 } else { 12 };
        if (!leaf && children.len() != bodies.len() + 1) || bodies.len() > u16::MAX as usize {
            return Err(corrupt("invalid node construction"));
        }
        let mut p = vec![0; self.pager.page_size()];
        if pg == 1 {
            p[..100].copy_from_slice(&self.pager.read(1)?[..100]);
        }
        p[h] = match (kind, leaf) {
            (TreeKind::Table, true) => 13,
            (TreeKind::Table, false) => 5,
            (TreeKind::Index, true) => 10,
            (TreeKind::Index, false) => 2,
        };
        set_u16(&mut p, h + 3, bodies.len());
        let mut top = u;
        for (i, body) in bodies.iter().enumerate() {
            let prefix = if leaf { 0 } else { 4 };
            let size = (prefix + body.len()).max(4);
            top = top
                .checked_sub(size)
                .filter(|&top| top >= header + bodies.len() * 2)
                .ok_or_else(|| corrupt("node exceeds page capacity"))?;
            set_u16(&mut p, header + 2 * i, top);
            if !leaf {
                set_u32(&mut p, top, children[i]);
            }
            p[top + prefix..top + prefix + body.len()].copy_from_slice(body);
        }
        set_u16(&mut p, h + 5, top); // 65536 is encoded as zero.
        if !leaf {
            set_u32(&mut p, h + 8, children[bodies.len()]);
        }
        let layout = super::view::Layout {
            kind,
            leaf,
            n: bodies.len(),
            h,
            header,
            top,
            usable: u,
            free: top - header - bodies.len() * 2,
        };
        self.pager.write_btree_page(pg, &p, layout)
    }
    pub(super) fn check_file(&mut self, roots: &[Pgno], max_errors: usize) -> Result<Vec<String>> {
        self.physical_integrity(roots, max_errors, false)
    }
}

#[path = "integrity.rs"]
mod integrity;
