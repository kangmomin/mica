//! CLI host dispatch shares one engine instantiation between disk and memory.
//! Forward every VFS hook so clocks, path resolution and durability stay owned
//! by the original host implementation, including its namespace and locks.
use mica_storage::vfs::{OpenOptions, Vfs, VfsFile};
use mica_types::{Result, datetime::LocalTime};
use mica_vfs_os::{OsMemoryVfs, OsVfs};

pub(crate) enum HostVfs {
    Memory(OsMemoryVfs),
    File(OsVfs),
}
pub(crate) enum HostFile {
    Memory(<OsMemoryVfs as Vfs>::File),
    File(<OsVfs as Vfs>::File),
}
macro_rules! forward {
    ($self:expr, $method:ident $(, $arg:expr)*) => {
        match $self {
            Self::Memory(inner) => inner.$method($($arg),*),
            Self::File(inner) => inner.$method($($arg),*),
        }
    };
}
impl Vfs for HostVfs {
    type File = HostFile;
    fn current_time(&self) -> Result<i64> {
        forward!(self, current_time)
    }
    fn local_time(&self, seconds: i64) -> Result<LocalTime> {
        forward!(self, local_time, seconds)
    }
    fn open(&self, path: &str, options: OpenOptions) -> Result<HostFile> {
        match self {
            Self::Memory(inner) => inner.open(path, options).map(HostFile::Memory),
            Self::File(inner) => inner.open(path, options).map(HostFile::File),
        }
    }
    fn delete(&self, path: &str) -> Result<()> {
        forward!(self, delete, path)
    }
    fn exists(&self, path: &str) -> Result<bool> {
        forward!(self, exists, path)
    }
    fn sync_dir(&self, path: &str) -> Result<()> {
        forward!(self, sync_dir, path)
    }
    fn full_path(&self, path: &str) -> Result<String> {
        forward!(self, full_path, path)
    }
}
impl VfsFile for HostFile {
    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<usize> {
        forward!(self, read_at, offset, buf)
    }
    fn write_at(&mut self, offset: u64, bytes: &[u8]) -> Result<()> {
        forward!(self, write_at, offset, bytes)
    }
    fn sync(&mut self) -> Result<()> {
        forward!(self, sync)
    }
    fn truncate(&mut self, len: u64) -> Result<()> {
        forward!(self, truncate, len)
    }
    fn size(&mut self) -> Result<u64> {
        forward!(self, size)
    }
}
