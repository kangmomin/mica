//! SQLite leaf edits without materializing or rebuilding unrelated cells.
use super::page::{set_u16, u16_at};
use super::view::{Layout, Page};
use super::*;

pub(super) struct Edited {
    pub bytes: Vec<u8>,
    pub layout: Layout,
}

impl Page {
    pub(super) fn edit_leaf(
        &self,
        slot: usize,
        remove: bool,
        body: Option<&[u8]>,
        root: bool,
    ) -> Result<Option<Edited>> {
        if !self.leaf {
            return Ok(None);
        }
        if slot > self.n || (remove && slot == self.n) {
            return Err(corrupt("invalid leaf edit position"));
        }
        let old = if remove { Some(self.cell(slot)?) } else { None };
        let reclaimed = old.as_ref().map_or(0, |c| c.size + 2);
        let needed = body.map_or(0, |b| b.len().max(4) + 2);
        if needed > self.free + reclaimed {
            return Ok(None);
        }
        let remaining = self.free + reclaimed - needed;
        let n = self.n - usize::from(remove) + usize::from(body.is_some());
        // Retain the existing rebalance trigger and root-collapse rules.
        if !root
            && (n == 0 || (body.is_none() && self.usable - self.h - remaining < self.usable / 3))
        {
            return Ok(None);
        }
        let mut bytes = self.image.to_vec();
        let mut layout = self.layout;
        if let (Some(old), Some(body)) = (&old, body)
            && old.size == body.len().max(4)
        {
            bytes[old.start..old.start + old.size].fill(0);
            bytes[old.start..old.start + body.len()].copy_from_slice(body);
            return Ok(Some(Edited { bytes, layout }));
        }
        if let Some(old) = old {
            // sqlite3.c:77233 dropCell: free content, then close the pointer gap.
            free_space(&mut bytes, &mut layout, old.start, old.size)?;
            bytes.copy_within(
                layout.header + 2 * (slot + 1)..layout.header + 2 * layout.n,
                layout.header + 2 * slot,
            );
            layout.n -= 1;
            layout.free += 2;
            if layout.n == 0 {
                set_u16(&mut bytes, layout.h + 1, 0);
                bytes[layout.h + 7] = 0;
                layout.top = layout.usable;
                layout.free = layout.usable - layout.header;
                set_u16(&mut bytes, layout.h + 5, layout.top);
            }
        }
        if let Some(body) = body {
            // sqlite3.c:77402 insertCellFast: allocate content before moving
            // the cell-pointer array. Four-byte minimum includes padding.
            let size = body.len().max(4);
            let at = allocate_space(&mut bytes, &mut layout, self.pg, size)?;
            bytes[at..at + size].fill(0);
            bytes[at..at + body.len()].copy_from_slice(body);
            let pointer = layout.header + 2 * slot;
            bytes.copy_within(pointer..layout.header + 2 * layout.n, pointer + 2);
            set_u16(&mut bytes, pointer, at);
            layout.n += 1;
            layout.free -= size + 2;
        }
        set_u16(&mut bytes, layout.h + 3, layout.n);
        Ok(Some(Edited { bytes, layout }))
    }
}

fn free_space(bytes: &mut [u8], l: &mut Layout, mut start: usize, size: usize) -> Result<()> {
    // SQLite freeSpace, sqlite3.c:71997–72114: sorted freeblocks coalesce
    // across up to three fragment bytes; a block at top extends the free gap.
    let mut end = start
        .checked_add(size)
        .filter(|&n| n <= l.usable)
        .ok_or_else(|| corrupt("free space crosses page end"))?;
    let mut link = l.h + 1;
    let mut next = u16_at(bytes, link)?;
    while next != 0 && next < start {
        if next <= link {
            return Err(corrupt("invalid freeblock chain"));
        }
        link = next;
        next = u16_at(bytes, link)?;
    }
    let mut fragments = 0;
    if next != 0 && end + 3 >= next {
        fragments = next
            .checked_sub(end)
            .ok_or_else(|| corrupt("overlapping freeblocks"))?;
        end = next + u16_at(bytes, next + 2)?;
        if end > l.usable {
            return Err(corrupt("freeblock crosses page end"));
        }
        next = u16_at(bytes, next)?;
    }
    if link != l.h + 1 {
        let previous_end = link + u16_at(bytes, link + 2)?;
        if previous_end + 3 >= start {
            fragments += start
                .checked_sub(previous_end)
                .ok_or_else(|| corrupt("overlapping freeblocks"))?;
            start = link;
        }
    }
    bytes[l.h + 7] = bytes[l.h + 7]
        .checked_sub(fragments as u8)
        .ok_or_else(|| corrupt("fragment accounting mismatch"))?;
    if start <= l.top {
        if start != l.top || link != l.h + 1 {
            return Err(corrupt("invalid freeblock at content boundary"));
        }
        set_u16(bytes, l.h + 1, next);
        l.top = end;
        set_u16(bytes, l.h + 5, end);
    } else {
        set_u16(bytes, link, start);
        set_u16(bytes, start, next);
        set_u16(bytes, start + 2, end - start);
    }
    l.free += size;
    Ok(())
}

fn allocate_space(bytes: &mut [u8], l: &mut Layout, pg: Pgno, size: usize) -> Result<usize> {
    // SQLite allocateSpace/pageFindSlot, sqlite3.c:71827–71980. A fitting
    // freeblock is usable only when there is also room for the new pointer.
    let gap = l.header + l.n * 2;
    if gap + 2 <= l.top {
        let mut link = l.h + 1;
        let mut block = u16_at(bytes, link)?;
        while block != 0 {
            let len = u16_at(bytes, block + 2)?;
            if let Some(left) = len.checked_sub(size) {
                if left >= 4 {
                    set_u16(bytes, block + 2, left);
                    return Ok(block + left);
                }
                if usize::from(bytes[l.h + 7]) + left <= 60 {
                    let next = u16_at(bytes, block)?;
                    set_u16(bytes, link, next);
                    bytes[l.h + 7] += left as u8;
                    return Ok(block);
                }
            }
            link = block;
            block = u16_at(bytes, link)?;
            if block != 0 && block <= link {
                return Err(corrupt("invalid freeblock chain"));
            }
        }
    }
    if gap + 2 + size > l.top {
        defragment(bytes, l, pg)?;
    }
    let top = l
        .top
        .checked_sub(size)
        .filter(|&top| top >= gap + 2)
        .ok_or_else(|| corrupt("leaf allocation exceeds free space"))?;
    l.top = top;
    set_u16(bytes, l.h + 5, top);
    Ok(top)
}

fn defragment(bytes: &mut [u8], l: &mut Layout, pg: Pgno) -> Result<()> {
    // SQLite defragmentPage, sqlite3.c:71692–71815. One temporary page image,
    // no decoded Node or per-cell allocations; preserve header/reserved bytes.
    let source = Page {
        image: Rc::from(&*bytes),
        pg,
        layout: *l,
    };
    let mut top = l.usable;
    let gap = l.header + l.n * 2;
    for slot in 0..l.n {
        let cell = source.cell(slot)?;
        top = top
            .checked_sub(cell.size)
            .filter(|&top| top >= gap)
            .ok_or_else(|| corrupt("cells exceed leaf capacity"))?;
        bytes[top..top + cell.size]
            .copy_from_slice(&source.image[cell.start..cell.start + cell.size]);
        set_u16(bytes, l.header + slot * 2, top);
    }
    if top - gap != l.free {
        return Err(corrupt("leaf free-space accounting mismatch"));
    }
    bytes[gap..top].fill(0);
    set_u16(bytes, l.h + 1, 0);
    bytes[l.h + 7] = 0;
    l.top = top;
    set_u16(bytes, l.h + 5, top);
    Ok(())
}
