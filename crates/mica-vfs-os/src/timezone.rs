//! Host timezone resolution. Rules are specified by POSIX.1-2024 §8.3 and
//! RFC 8536/9636, with the approved v6 plan's observed O2 cache/fallback rules.
//! No libc implementation code is used or translated.
mod posix;
#[cfg(test)]
mod tests;
mod tzif;

use mica_types::{Error, Result, ResultCode, datetime::LocalTime};
use posix::Posix;
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::Mutex,
};
use tzif::Tzif;

static CACHE: Mutex<TzCache> = Mutex::new(TzCache { entry: None });

fn unavailable() -> Error {
    Error::new(ResultCode::Error, "local time unavailable")
}

pub(crate) fn local_time(seconds: i64) -> Result<LocalTime> {
    // Read both environment variables on every conversion, but TZDIR is not a
    // cache key. Tests pass values directly rather than mutate the environment.
    let tz = std::env::var_os("TZ");
    let dir = std::env::var_os("TZDIR");
    CACHE
        .lock()
        .map_err(|_| unavailable())?
        .local_time(tz.as_deref(), dir.as_deref(), seconds)
}

enum Zone {
    Posix(Posix),
    File(Tzif),
}
impl Zone {
    fn local_time(&self, seconds: i64) -> Option<LocalTime> {
        match self {
            Self::Posix(p) => civil(seconds.checked_add(i64::from(p.offset(seconds)?))?),
            Self::File(tz) => tz.local_time(seconds),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileIdentity {
    device: u64,
    inode: u64,
    modified_seconds: i64,
}
fn identity(metadata: &fs::Metadata) -> Option<FileIdentity> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(FileIdentity {
            device: metadata.dev(),
            inode: metadata.ino(),
            modified_seconds: metadata.mtime(),
        })
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        None
    }
}
struct Entry {
    key: OsString,
    zone: Option<Zone>,
    identity: Option<FileIdentity>,
}
#[derive(Default)]
struct TzCache {
    entry: Option<Entry>,
}
impl TzCache {
    fn local_time(
        &mut self,
        tz: Option<&OsStr>,
        dir: Option<&OsStr>,
        seconds: i64,
    ) -> Result<LocalTime> {
        let original = match tz {
            None => OsStr::new("/etc/localtime"),
            Some(s) if s.is_empty() => OsStr::new("Universal"),
            Some(s) => s,
        };
        // Unix TZ values and filenames are bytes, not necessarily UTF-8. Strip
        // only the optional ASCII colon; preserve every remaining byte in the key.
        #[cfg(unix)]
        let key = {
            use std::os::unix::ffi::OsStrExt;
            let bytes = original.as_bytes();
            OsStr::from_bytes(bytes.strip_prefix(b":").unwrap_or(bytes))
        };
        #[cfg(not(unix))]
        let key = {
            let text = original.to_str().ok_or_else(unavailable)?;
            OsStr::new(text.strip_prefix(':').unwrap_or(text))
        };
        if self.entry.as_ref().is_none_or(|e| e.key != key) {
            let entry = Self::resolve(key, dir, self.entry.take());
            self.entry = Some(entry);
        }
        self.entry
            .as_ref()
            .and_then(|e| e.zone.as_ref())
            .and_then(|z| z.local_time(seconds))
            .ok_or_else(unavailable)
    }
    fn resolve(key: &OsStr, dir: Option<&OsStr>, previous: Option<Entry>) -> Entry {
        let mut entry = Entry {
            key: key.to_owned(),
            zone: None,
            identity: None,
        };
        if key.is_empty() {
            entry.zone = Some(Zone::Posix(Posix::utc()));
            return entry;
        }
        let path = if key.as_encoded_bytes().starts_with(b"/") {
            PathBuf::from(key)
        } else {
            Path::new(
                dir.filter(|s| !s.is_empty())
                    .unwrap_or(OsStr::new("/usr/share/zoneinfo")),
            )
            .join(key)
        };
        if let Ok(metadata) = fs::metadata(&path)
            && metadata.is_file()
        {
            let id = identity(&metadata);
            // Only the previous file is reusable, and only after the key changes.
            // Nanoseconds, length and path spelling are not part of the identity.
            if id.is_some()
                && let Some(old) = &previous
                && old.identity == id
            {
                // Move the decoded tables; cloning a large TZif can exhaust the
                // address space even when the original file fits comfortably.
                entry.zone = previous.and_then(|old| old.zone);
                entry.identity = id;
                return entry;
            }
            drop(previous);
            match read_zone(&path, &metadata) {
                Ok(bytes) if bytes.starts_with(b"TZif") => {
                    entry.zone = Tzif::parse(&bytes).map(Zone::File);
                    // A malformed TZif is unsupported, not a retained file interpretation.
                    if entry.zone.is_some() {
                        entry.identity = id;
                    }
                    return entry;
                }
                // Allocation failure must not silently become a UTC fallback.
                Err(e) if e.kind() == io::ErrorKind::OutOfMemory => return entry,
                _ => {}
            }
        }
        entry.zone = Posix::parse(key.as_encoded_bytes())
            .or_else(|| Posix::unreadable_name_or_offset(key.as_encoded_bytes()).then(Posix::utc))
            .map(Zone::Posix);
        entry
    }
}

fn read_zone(path: &Path, metadata: &fs::Metadata) -> io::Result<Vec<u8>> {
    let mut file = fs::File::open(path)?;
    let mut bytes = Vec::new();
    let size = usize::try_from(metadata.len()).map_err(|_| io::ErrorKind::OutOfMemory)?;
    bytes
        .try_reserve_exact(size)
        .map_err(|_| io::ErrorKind::OutOfMemory)?;
    // Read::read_to_end also uses fallible reservation if the file grows.
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn leap_year(y: i32) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

// Gregorian 400-year cycles with March as month zero; these inverse operations
// avoid iterating years or relying on host date/time libraries.
fn days_from_civil(year: i32, month: i32, day: i32) -> i64 {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = i64::from(month) + if month > 2 { -3 } else { 9 };
    era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + (153 * mp + 2) / 5 + i64::from(day)
        - 1
        - 719468
}
fn civil(seconds: i64) -> Option<LocalTime> {
    let days = seconds.div_euclid(86400) + 719468;
    let era = days.div_euclid(146097);
    let doe = days - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = i32::try_from(yoe + era * 400 + i64::from(month <= 2)).ok()?;
    let day_seconds = seconds.rem_euclid(86400);
    Some(LocalTime {
        year,
        month: month as u8,
        day: day as u8,
        hour: (day_seconds / 3600) as u8,
        minute: ((day_seconds / 60) % 60) as u8,
        second: (day_seconds % 60) as u8,
    })
}
