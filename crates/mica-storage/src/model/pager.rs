use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use mica_types::{Error, Result, ResultCode};

use super::misuse;
use crate::pager::{
    HEADER_DB_SIZE, HEADER_FREELIST_COUNT, PAGER_OWNED_HEADER, PageRef, Pager, Pgno, SavepointId,
    TxnState,
};

#[derive(Clone, Default)]
struct Image {
    pages: Vec<PageRef>,
    free: BTreeSet<Pgno>,
}

/// Reference [`Pager`]: committed state lives in a shared cell so [`ModelPager::reopen`] can
/// simulate closing and reopening the database.
pub struct ModelPager {
    page_size: usize,
    reserved: usize,
    committed: Rc<RefCell<Image>>,
    state: TxnState,
    view: Image,
    savepoints: Vec<(SavepointId, Image)>,
    next_savepoint: u32,
}

impl ModelPager {
    /// Empty database.
    pub fn new(page_size: usize, reserved: usize) -> ModelPager {
        assert!(page_size.is_power_of_two() && (512..=65536).contains(&page_size));
        assert!(reserved < 256 && page_size - reserved >= 480);
        ModelPager {
            page_size,
            reserved,
            committed: Rc::new(RefCell::new(Image::default())),
            state: TxnState::None,
            view: Image::default(),
            savepoints: Vec::new(),
            next_savepoint: 0,
        }
    }

    /// A new pager over the same committed state (uncommitted changes of `self` are lost).
    pub fn reopen(&self) -> ModelPager {
        ModelPager {
            page_size: self.page_size,
            reserved: self.reserved,
            committed: Rc::clone(&self.committed),
            state: TxnState::None,
            view: Image::default(),
            savepoints: Vec::new(),
            // Never reset, so an expired savepoint handle never names a new savepoint.
            next_savepoint: self.next_savepoint,
        }
    }

    fn require_txn(&self) -> Result<()> {
        if self.state == TxnState::None {
            Err(misuse("no transaction"))
        } else {
            Ok(())
        }
    }

    fn require_write(&self) -> Result<()> {
        if self.state == TxnState::Write {
            Ok(())
        } else {
            Err(misuse("no write transaction"))
        }
    }

    fn check_pgno(&self, pgno: Pgno) -> Result<usize> {
        let count = self.view.pages.len();
        match usize::try_from(pgno) {
            Ok(n) if n >= 1 && n <= count => Ok(n - 1),
            _ => Err(Error::new(
                ResultCode::Corrupt,
                format!("page {pgno} out of range 1..={count}"),
            )),
        }
    }

    fn new_page1(&self) -> Vec<u8> {
        let mut page = vec![0u8; self.page_size];
        page[..16].copy_from_slice(b"SQLite format 3\0");
        let encoded_size = if self.page_size == 65536 {
            1u16
        } else {
            self.page_size as u16
        };
        page[16..18].copy_from_slice(&encoded_size.to_be_bytes());
        page[18] = 2; // WAL write version
        page[19] = 2; // WAL read version
        page[20] = self.reserved as u8;
        page[21] = 64;
        page[22] = 32;
        page[23] = 32;
        page[24..28].copy_from_slice(&1u32.to_be_bytes()); // change counter
        // Caller-owned header fields (schema cookie, schema format, encoding, user version, …)
        // start zeroed, as in SQLite's newDatabase(); the engine sets them.
        page[92..96].copy_from_slice(&1u32.to_be_bytes()); // version-valid-for
        page[96..100].copy_from_slice(&3_045_001u32.to_be_bytes());
        page
    }

    /// Rewrites the pager-maintained counters in page 1 of the current view.
    fn sync_header(&mut self) {
        let Some(first) = self.view.pages.first() else {
            return;
        };
        let mut page = first.to_vec();
        let count = self.view.pages.len() as u32;
        let trunk = self.view.free.iter().next().copied().unwrap_or(0);
        page[HEADER_DB_SIZE..HEADER_DB_SIZE + 4].copy_from_slice(&count.to_be_bytes());
        page[32..36].copy_from_slice(&trunk.to_be_bytes());
        page[HEADER_FREELIST_COUNT..HEADER_FREELIST_COUNT + 4]
            .copy_from_slice(&(self.view.free.len() as u32).to_be_bytes());
        self.view.pages[0] = page.into();
    }
}

impl Pager for ModelPager {
    fn page_size(&self) -> usize {
        self.page_size
    }

    fn usable_size(&self) -> usize {
        self.page_size - self.reserved
    }

    fn txn_state(&self) -> TxnState {
        self.state
    }

    fn begin_read(&mut self) -> Result<()> {
        if self.state == TxnState::None {
            self.view = self.committed.borrow().clone();
            self.state = TxnState::Read;
        }
        Ok(())
    }

    fn begin_write(&mut self) -> Result<()> {
        match self.state {
            TxnState::Write => Err(misuse("write transaction already open")),
            TxnState::None => {
                self.view = self.committed.borrow().clone();
                self.state = TxnState::Write;
                Ok(())
            }
            TxnState::Read => {
                self.state = TxnState::Write;
                Ok(())
            }
        }
    }

    fn commit(&mut self) -> Result<()> {
        self.require_txn()?;
        if self.state == TxnState::Write {
            *self.committed.borrow_mut() = std::mem::take(&mut self.view);
        }
        self.view = Image::default();
        self.savepoints.clear();
        self.state = TxnState::None;
        Ok(())
    }

    fn rollback(&mut self) -> Result<()> {
        self.view = Image::default();
        self.savepoints.clear();
        self.state = TxnState::None;
        Ok(())
    }

    fn page_count(&mut self) -> Result<Pgno> {
        self.require_txn()?;
        Ok(self.view.pages.len() as Pgno)
    }

    fn freelist_count(&mut self) -> Result<u32> {
        self.require_txn()?;
        Ok(self.view.free.len() as u32)
    }

    fn read(&mut self, pgno: Pgno) -> Result<PageRef> {
        self.require_txn()?;
        let index = self.check_pgno(pgno)?;
        Ok(Rc::clone(&self.view.pages[index]))
    }

    fn write(&mut self, pgno: Pgno, data: &[u8]) -> Result<()> {
        self.require_write()?;
        let index = self.check_pgno(pgno)?;
        if data.len() != self.page_size {
            return Err(misuse("page buffer has the wrong length"));
        }
        let mut page = data.to_vec();
        if pgno == 1 {
            let current = &self.view.pages[0];
            for range in PAGER_OWNED_HEADER {
                page[range.clone()].copy_from_slice(&current[range]);
            }
        }
        self.view.pages[index] = page.into();
        Ok(())
    }

    fn allocate(&mut self) -> Result<Pgno> {
        self.require_write()?;
        let pgno = if let Some(pgno) = self.view.free.pop_first() {
            self.view.pages[pgno as usize - 1] = vec![0u8; self.page_size].into();
            pgno
        } else {
            let pgno = Pgno::try_from(self.view.pages.len() + 1)
                .map_err(|_| Error::new(ResultCode::Full, "database is full"))?;
            let page = if pgno == 1 {
                self.new_page1()
            } else {
                vec![0u8; self.page_size]
            };
            self.view.pages.push(page.into());
            pgno
        };
        self.sync_header();
        Ok(pgno)
    }

    fn free(&mut self, pgno: Pgno) -> Result<()> {
        self.require_write()?;
        self.check_pgno(pgno)?;
        if pgno == 1 {
            return Err(misuse("page 1 cannot be freed"));
        }
        if !self.view.free.insert(pgno) {
            return Err(misuse("page is already free"));
        }
        self.sync_header();
        Ok(())
    }

    fn savepoint(&mut self) -> Result<SavepointId> {
        self.require_write()?;
        // Handles are never reused, not even across reopen, so the u32 space can run out: a
        // controlled error, not a wrap that would revive an expired handle (SR27a F6).
        self.next_savepoint = self
            .next_savepoint
            .checked_add(1)
            .ok_or_else(|| Error::new(ResultCode::Full, "savepoint handles exhausted"))?;
        let id = SavepointId(self.next_savepoint);
        self.savepoints.push((id, self.view.clone()));
        Ok(id)
    }

    fn release(&mut self, sp: SavepointId) -> Result<()> {
        self.require_write()?;
        let position = self
            .savepoints
            .iter()
            .position(|(id, _)| *id == sp)
            .ok_or_else(|| misuse("unknown savepoint"))?;
        self.savepoints.truncate(position);
        Ok(())
    }

    fn rollback_to(&mut self, sp: SavepointId) -> Result<()> {
        self.require_write()?;
        let position = self
            .savepoints
            .iter()
            .position(|(id, _)| *id == sp)
            .ok_or_else(|| misuse("unknown savepoint"))?;
        self.savepoints.truncate(position + 1);
        self.view = self.savepoints[position].1.clone();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn savepoint_handles_run_out_with_an_error() {
        let mut m = ModelPager::new(512, 0);
        m.next_savepoint = u32::MAX - 1;
        m.begin_write().unwrap();
        let sp = m.savepoint().unwrap();
        assert_eq!(sp, SavepointId(u32::MAX));
        m.release(sp).unwrap();
        assert_eq!(m.savepoint().unwrap_err().code, ResultCode::Full);
        assert_eq!(
            m.txn_state(),
            TxnState::Write,
            "the failed savepoint leaves the transaction"
        );
        assert_eq!(m.next_savepoint, u32::MAX, "no handle is reused");
    }
}
