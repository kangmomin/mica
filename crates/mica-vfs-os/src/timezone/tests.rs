use super::*;
use std::{
    fs::File,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, UNIX_EPOCH},
};

// All fixtures are generated in private temporary directories. No environment
// mutation or process-global cache reset, so tests can run concurrently.
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/datetime-tmp")
            .join(format!(
                "{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn file(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_owned()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn fixture(
    version: u8,
    types: &[(i32, bool)],
    transitions: &[(i64, u8)],
    leaps: &[(i64, i32)],
    footer: &str,
    indicators: bool,
) -> Vec<u8> {
    fn block(
        out: &mut Vec<u8>,
        version: u8,
        wide: bool,
        types: &[(i32, bool)],
        transitions: &[(i64, u8)],
        leaps: &[(i64, i32)],
        indicators: bool,
    ) {
        out.extend_from_slice(b"TZif");
        out.push(version);
        out.extend_from_slice(&[0; 15]);
        let flags = if indicators { types.len() as i32 } else { 0 };
        for n in [
            flags,
            flags,
            leaps.len() as i32,
            transitions.len() as i32,
            types.len() as i32,
            4,
        ] {
            out.extend_from_slice(&n.to_be_bytes());
        }
        for &(t, _) in transitions {
            if wide {
                out.extend_from_slice(&t.to_be_bytes());
            } else {
                out.extend_from_slice(&(t as i32).to_be_bytes());
            }
        }
        for &(_, idx) in transitions {
            out.push(idx);
        }
        for &(offset, dst) in types {
            out.extend_from_slice(&offset.to_be_bytes());
            out.push(u8::from(dst));
            out.push(0);
        }
        out.extend_from_slice(b"ABC\0");
        for &(t, correction) in leaps {
            if wide {
                out.extend_from_slice(&t.to_be_bytes());
            } else {
                out.extend_from_slice(&(t as i32).to_be_bytes());
            }
            out.extend_from_slice(&correction.to_be_bytes());
        }
        if indicators {
            out.extend(std::iter::repeat_n(1, types.len() * 2));
        }
    }
    let mut out = Vec::new();
    block(
        &mut out,
        version,
        false,
        types,
        transitions,
        leaps,
        indicators,
    );
    if version != 0 {
        block(
            &mut out,
            version,
            true,
            types,
            transitions,
            leaps,
            indicators,
        );
        out.push(b'\n');
        out.extend_from_slice(footer.as_bytes());
        out.push(b'\n');
    }
    out
}
fn fixed(version: u8, offset: i32) -> Vec<u8> {
    fixture(version, &[(offset, false)], &[], &[], "", false)
}
fn hour(cache: &mut TzCache, tz: Option<&str>, dir: Option<&str>) -> Result<u8> {
    cache
        .local_time(tz.map(OsStr::new), dir.map(OsStr::new), 946684800)
        .map(|t| t.hour)
}
fn modified(path: &str, nanos: u64) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_nanos(nanos))
        .unwrap();
}

#[test]
fn gregorian_cycles_roundtrip_and_boundaries() {
    for y in [-4713, -1, 0, 1, 1600, 1900, 1970, 2000, 2024, 2100, 9999] {
        for m in 1..=12 {
            let t = civil(days_from_civil(y, m, 1) * 86400).unwrap();
            assert_eq!((t.year, t.month, t.day), (y, m as u8, 1));
        }
    }
    assert_eq!(
        civil(-1).unwrap(),
        LocalTime {
            year: 1969,
            month: 12,
            day: 31,
            hour: 23,
            minute: 59,
            second: 59
        }
    );
    assert!(civil(i64::MAX).is_none());
    assert!(civil(i64::MIN).is_none());
}

#[test]
fn tzif_types_transitions_footer_and_validation() {
    for version in [0, b'2', b'3', b'4'] {
        let bytes = fixture(
            version,
            &[(3600, true), (7200, false)],
            &[(946684800, 0), (978307200, 1)],
            &[],
            if version == 0 { "" } else { "UTC0" },
            true,
        );
        let tz = Tzif::parse(&bytes).unwrap();
        assert_eq!(tz.local_time(946684799).unwrap().hour, 1); // first non-DST type
        assert_eq!(tz.local_time(946684800).unwrap().hour, 1);
        assert_eq!(
            tz.local_time(978307200).unwrap().hour,
            if version == 0 { 2 } else { 0 }
        );
        assert_eq!(
            tz.local_time(978307201).unwrap().hour,
            if version == 0 { 2 } else { 0 }
        );
        for end in 0..bytes.len() {
            assert!(
                Tzif::parse(&bytes[..end]).is_none(),
                "version {version}, length {end}"
            );
        }
    }
    let all_dst = fixture(0, &[(3600, true), (7200, true)], &[], &[], "", false);
    assert_eq!(
        Tzif::parse(&all_dst)
            .unwrap()
            .local_time(946684800)
            .unwrap()
            .hour,
        1
    );
    for (pos, value) in [(4, b'9'), (20, 127), (39, 0), (48, 2), (49, 4), (53, b'x')] {
        let mut bytes = fixed(0, 0);
        bytes[pos] = value;
        assert!(Tzif::parse(&bytes).is_none(), "bad field {pos}");
    }
    assert!(
        Tzif::parse(&fixture(
            0,
            &[(0, false)],
            &[(2, 0), (1, 0)],
            &[],
            "",
            false
        ))
        .is_none()
    );
    assert!(Tzif::parse(&fixture(0, &[(0, false)], &[(1, 1)], &[], "", false)).is_none());
}

#[test]
fn leap_seconds_truncated_tables_and_expiration_cross_product() {
    for version in [0, b'2', b'4'] {
        for offset in [0, 30, -30] {
            let tz = Tzif::parse(&fixture(
                version,
                &[(offset, false)],
                &[],
                &[(1483228800, 1)],
                "",
                false,
            ))
            .unwrap();
            for t in [1483228799, 1483228800, 1483228801] {
                let mut expected =
                    civil(t + i64::from(offset) - i64::from(t >= 1483228800)).unwrap();
                if t == 1483228800 {
                    expected.second += 1;
                }
                assert_eq!(tz.local_time(t), Some(expected));
            }
            for correction in [1, -1] {
                for gap in [1, 100, 2_419_198, 2_419_199] {
                    let start = 78796800;
                    let end = start + gap;
                    let tz = Tzif::parse(&fixture(
                        version,
                        &[(offset, false)],
                        &[],
                        &[(start, correction), (end, correction)],
                        "",
                        false,
                    ))
                    .unwrap();
                    for t in [end - 1, end, end + 1] {
                        let mut expected =
                            civil(t + i64::from(offset) - i64::from(correction)).unwrap();
                        if t == start && correction > 0 {
                            expected.second += 1;
                        }
                        assert_eq!(
                            tz.local_time(t),
                            Some(expected),
                            "v{version} gap{gap} corr{correction} offset{offset} t{t}"
                        );
                    }
                }
            }
        }
        let tz = Tzif::parse(&fixture(
            version,
            &[(0, false)],
            &[],
            &[(1483228826, 27)],
            "",
            false,
        ))
        .unwrap();
        assert_eq!(tz.local_time(1483228826).unwrap().second, 60);
        assert_eq!(tz.local_time(1483228860).unwrap().second, 33);
        let tz = Tzif::parse(&fixture(
            version,
            &[(0, false)],
            &[],
            &[(78796800, -1), (94694400, -2)],
            "",
            false,
        ))
        .unwrap();
        assert_eq!(tz.local_time(78796800).unwrap().second, 1);
        assert_eq!(tz.local_time(94694400).unwrap().second, 2);
        for leaps in [
            vec![(-1, 1)],
            vec![(100, 1), (99, 2)],
            vec![(100, 1), (101, 2)],
            vec![(100, 1), (3000000, 3)],
            vec![(100, 1), (101, 1), (3000000, 2)],
        ] {
            assert!(
                Tzif::parse(&fixture(version, &[(0, false)], &[], &leaps, "", false)).is_none()
            );
        }
    }
}

#[test]
fn normalized_key_ignores_tzdir_and_same_key_file_changes() {
    let a = Temp::new();
    let b = Temp::new();
    fs::write(a.file("Zone"), fixed(0, 3600)).unwrap();
    fs::write(b.file("Zone"), fixed(0, 7200)).unwrap();
    fs::write(a.file("Universal"), fixed(0, 3600)).unwrap();
    fs::write(b.file("Universal"), fixed(0, 7200)).unwrap();
    let mut cache = TzCache::default();
    let ad = a.0.to_str();
    let bd = b.0.to_str();
    assert_eq!(hour(&mut cache, Some("Zone"), ad).unwrap(), 1);
    assert_eq!(hour(&mut cache, Some(":Zone"), bd).unwrap(), 1);
    assert_eq!(hour(&mut cache, Some("./Zone"), bd).unwrap(), 2);
    assert_eq!(hour(&mut cache, Some(""), ad).unwrap(), 1);
    assert_eq!(hour(&mut cache, Some("Universal"), bd).unwrap(), 1);
    fs::write(a.file("Universal"), fixed(0, 10800)).unwrap();
    assert_eq!(hour(&mut cache, Some(""), ad).unwrap(), 1);
    assert_eq!(hour(&mut cache, Some(":"), bd).unwrap(), 0);
    assert_eq!(hour(&mut cache, Some("Asia/Seoul"), Some("")).unwrap(), 9);
    assert_eq!(hour(&mut cache, Some("../missing"), ad).unwrap(), 0);
}

#[cfg(unix)]
#[test]
fn file_identity_reuse_seconds_inode_and_size() {
    let temp = Temp::new();
    let a = temp.file("A");
    let b = temp.file("B");
    let alias = temp.file("./A");
    let base = 946_684_800_000_000_000;
    fs::write(&a, fixed(0, 3600)).unwrap();
    fs::hard_link(&a, &b).unwrap();
    modified(&a, base);
    let mut cache = TzCache::default();
    assert_eq!(hour(&mut cache, Some(&a), None).unwrap(), 1);
    fs::write(&a, fixed(0, 7200)).unwrap();
    modified(&a, base);
    assert_eq!(hour(&mut cache, Some(&b), None).unwrap(), 1);
    assert_eq!(hour(&mut cache, Some(&alias), None).unwrap(), 1);
    modified(&a, base + 1);
    assert_eq!(hour(&mut cache, Some(&a), None).unwrap(), 1);
    modified(&a, base + 2_000_000_000);
    assert_eq!(hour(&mut cache, Some(&b), None).unwrap(), 2);
    // A different inode replaces A, even with the same mtime seconds.
    fs::remove_file(&a).unwrap();
    fs::write(&a, fixed(0, 10800)).unwrap();
    modified(&a, base + 2_000_000_000);
    assert_eq!(hour(&mut cache, Some(&a), None).unwrap(), 3);
    // Size changes do not invalidate a file interpretation with identical identity.
    let mut cache = TzCache::default();
    fs::write(&b, fixed(0, 3600)).unwrap();
    modified(&b, base);
    assert_eq!(hour(&mut cache, Some(&b), None).unwrap(), 1);
    fs::write(&b, fixed(b'4', 7200)).unwrap();
    modified(&b, base);
    assert_eq!(hour(&mut cache, Some(&temp.file("./B")), None).unwrap(), 1);
}

#[cfg(unix)]
#[test]
fn cache_nanosecond_crossing_deleted_path_and_single_entry() {
    let base = 946_684_800_000_000_000;
    let temp = Temp::new();
    let a = temp.file("A");
    let b = temp.file("B");
    let c = temp.file("C");
    fs::write(&a, fixed(0, 3600)).unwrap();
    fs::hard_link(&a, &b).unwrap();
    modified(&a, base + 999_999_999);
    let mut cache = TzCache::default();
    assert_eq!(hour(&mut cache, Some(&a), None).unwrap(), 1);
    fs::write(&a, fixed(0, 7200)).unwrap();
    modified(&a, base + 1_000_000_000);
    assert_eq!(hour(&mut cache, Some(&b), None).unwrap(), 2);
    // The same key survives deletion; a missing alias invalidates the file identity.
    let mut cache = TzCache::default();
    fs::write(&a, fixed(0, 3600)).unwrap();
    modified(&a, base);
    assert_eq!(hour(&mut cache, Some(&a), None).unwrap(), 1);
    fs::remove_file(&a).unwrap();
    fs::write(&b, fixed(0, 7200)).unwrap();
    modified(&b, base);
    assert_eq!(hour(&mut cache, Some(&a), None).unwrap(), 1);
    assert_eq!(hour(&mut cache, Some(&temp.file("./A")), None).unwrap(), 0);
    assert_eq!(hour(&mut cache, Some(&b), None).unwrap(), 2);
    // Returning to a previously seen key must reread after another file.
    fs::write(&a, fixed(0, 3600)).unwrap();
    fs::write(&c, fixed(0, 10800)).unwrap();
    modified(&a, base);
    assert_eq!(hour(&mut cache, Some(&a), None).unwrap(), 1);
    assert_eq!(hour(&mut cache, Some(&c), None).unwrap(), 3);
    fs::write(&a, fixed(0, 7200)).unwrap();
    modified(&a, base);
    assert_eq!(hour(&mut cache, Some(&a), None).unwrap(), 2);
}

#[cfg(unix)]
#[test]
fn intervening_non_file_or_default_zone_invalidates_previous_identity() {
    let temp = Temp::new();
    let a = temp.file("A");
    let base = 946_684_800_000_000_000;
    for middle in [Some("UTC0"), Some("ABC"), Some("ABC5x"), None] {
        let mut cache = TzCache::default();
        fs::write(&a, fixed(0, 3600)).unwrap();
        modified(&a, base);
        assert_eq!(hour(&mut cache, Some(&a), None).unwrap(), 1);
        fs::write(&a, fixed(0, 7200)).unwrap();
        modified(&a, base);
        let result = hour(&mut cache, middle, None);
        if middle == Some("ABC5x") {
            assert_eq!(result.unwrap_err().message, "local time unavailable");
        }
        assert_eq!(hour(&mut cache, Some(&a), None).unwrap(), 2);
    }
}

#[cfg(unix)]
#[test]
fn same_key_keeps_replaced_symlink_target() {
    use std::os::unix::fs::symlink;
    let temp = Temp::new();
    let a = temp.file("A");
    let b = temp.file("B");
    let l = temp.file("L");
    fs::write(&a, fixed(0, 3600)).unwrap();
    fs::write(&b, fixed(0, 7200)).unwrap();
    symlink(&a, &l).unwrap();
    let mut cache = TzCache::default();
    assert_eq!(hour(&mut cache, Some(&l), None).unwrap(), 1);
    fs::remove_file(&l).unwrap();
    symlink(&b, &l).unwrap();
    assert_eq!(hour(&mut cache, Some(&l), None).unwrap(), 1);
    assert_eq!(hour(&mut cache, Some(&temp.file("./L")), None).unwrap(), 2);
}
