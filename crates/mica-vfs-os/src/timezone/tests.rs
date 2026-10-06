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
    hour_os(cache, tz.map(OsStr::new), dir.map(OsStr::new))
}
fn hour_os(cache: &mut TzCache, tz: Option<&OsStr>, dir: Option<&OsStr>) -> Result<u8> {
    cache.local_time(tz, dir, 946684800).map(|t| t.hour)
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
fn tzif_without_transitions_ignores_fixed_and_dst_footers() {
    // O2: TZ=<fixture> .oracles/build/sqlite3 :memory:
    // "SELECT datetime(1719792000,'unixepoch','localtime');"
    // Both footers give 2024-07-01 01:00:00, using the +01:00 local type.
    for footer in ["<+02>-2", "<+01>-1<+02>,M3.5.0,M10.5.0/3"] {
        let bytes = fixture(b'2', &[(3600, false)], &[], &[], footer, false);
        let zone = Tzif::parse(&bytes).unwrap();
        assert_eq!(zone.local_time(1719792000).unwrap().hour, 1);
    }
}

#[test]
fn tzif_declared_blocks_larger_than_file_are_rejected() {
    for version in [0, b'2'] {
        let mut bytes = fixed(version, 3600);
        bytes.resize(1024, 0);
        bytes[32..36].copy_from_slice(&3_000_000_i32.to_be_bytes());
        assert!(Tzif::parse(&bytes).is_none());
        let header = bytes[..44].try_into().unwrap();
        let mut input = std::io::Cursor::new(&bytes[44..]);
        let remaining = input.get_ref().len() as u64;
        assert!(Tzif::read(&mut input, header, Some(remaining)).is_none());
        assert_eq!(input.position(), 0); // Reject before even reading a block.
    }
    let mut bytes = fixed(b'2', 3600);
    // The empty v1 block is 10 bytes, so the retained header starts at 54.
    bytes[86..90].copy_from_slice(&3_000_000_i32.to_be_bytes());
    bytes.resize(1024, 0);
    assert!(Tzif::parse(&bytes).is_none());
    let header = bytes[..44].try_into().unwrap();
    let mut input = std::io::Cursor::new(&bytes[44..]);
    let remaining = input.get_ref().len() as u64;
    assert!(Tzif::read(&mut input, header, Some(remaining)).is_none());
    assert_eq!(input.position(), 54); // Only v1 and the second header were read.

    // The retained block fits the original remaining length, but the sum of
    // v1 + second header + retained block does not: one block byte is missing.
    let mut bytes = fixed(b'2', 3600);
    bytes.truncate(107);
    let header = bytes[..44].try_into().unwrap();
    let mut input = std::io::Cursor::new(&bytes[44..]);
    let remaining = input.get_ref().len() as u64;
    assert!(Tzif::read(&mut input, header, Some(remaining)).is_none());
    assert_eq!(input.position(), 54);
}

#[test]
fn tzif_stream_without_known_length_preserves_validation() {
    for version in [0, b'2'] {
        let bytes = fixture(version, &[(3600, false)], &[(0, 0)], &[], "<+01>-1", false);
        let header = bytes[..44].try_into().unwrap();
        let mut input = &bytes[44..];
        let zone = Tzif::read(&mut input, header, None).unwrap();
        assert_eq!(zone.local_time(1719792000).unwrap().hour, 1);
        let mut short = &bytes[44..bytes.len() - 1];
        assert!(Tzif::read(&mut short, header, None).is_none());
    }
}

#[test]
fn discarded_v1_block_still_validates_every_field() {
    let valid = fixture(
        b'2',
        &[(3600, false), (7200, true)],
        &[(0, 0), (10, 1)],
        &[(1, 1), (3_000_000, 2)],
        "UTC0",
        true,
    );
    assert!(Tzif::parse(&valid).is_some());
    for (offset, replacement) in [
        (4, vec![b'9']),                    // version
        (5, vec![1]),                       // reserved header byte
        (23, vec![1]),                      // indicator count != type count
        (39, vec![0]),                      // no local types
        (43, vec![0]),                      // no abbreviation bytes
        (48, 0_i32.to_be_bytes().to_vec()), // transitions not increasing
        (52, vec![2]),                      // transition type out of range
        (54, i32::MIN.to_be_bytes().to_vec()),
        (58, vec![2]),    // invalid DST flag
        (59, vec![4]),    // abbreviation index out of range
        (69, vec![b'x']), // unterminated abbreviation
        (70, (-1_i32).to_be_bytes().to_vec()),
        (78, 0_i32.to_be_bytes().to_vec()), // leap time not increasing
        (78, 2_i32.to_be_bytes().to_vec()), // leap interval too short
        (82, 3_i32.to_be_bytes().to_vec()), // invalid correction step
        (86, vec![0]),                      // UT indicator requires standard time
        (88, vec![2]),                      // invalid UT indicator
        (94, vec![b'3']),                   // second header version differs
    ] {
        let mut bytes = valid.clone();
        bytes[offset..offset + replacement.len()].copy_from_slice(&replacement);
        assert!(Tzif::parse(&bytes).is_none(), "invalid field at {offset}");
    }
}

#[test]
fn tzif_footer_stream_accepts_long_names_and_rule_zeroes() {
    // POSIX names and rule-number leading zeroes have no finite length limit.
    // Exercise more than one input chunk without imposing a footer size limit.
    let name = "A".repeat(12_000);
    let zeroes = "0".repeat(12_000);
    for footer in [
        format!("{name}-1"),
        format!("<{name}+1>-1"),
        format!("{name}-1<{name}+2>,M{zeroes}3.{zeroes}2.{zeroes}0,M11.1.0"),
        format!("{name}-1BBB,J{zeroes}60,J{zeroes}300"),
        format!("{name}-1BBB,{zeroes}60,{zeroes}300"),
    ] {
        let bytes = fixture(b'2', &[(3600, false)], &[(0, 0)], &[], &footer, false);
        let zone = Tzif::parse(&bytes).unwrap();
        assert_eq!(zone.local_time(946684800).unwrap().hour, 1);
    }
    for footer in ["ABC000", "ABC0DEF,M3.2.0/0002,M11.1.0", "ABC0\n", "ABC0\nx"] {
        assert!(Tzif::parse(&fixture(b'2', &[(0, false)], &[], &[], footer, false)).is_none());
    }
    let mut bytes = fixed(b'2', 0);
    assert!(Tzif::parse(&bytes).is_some()); // empty footer
    bytes.pop();
    assert!(Tzif::parse(&bytes).is_none()); // missing closing newline
    bytes.push(b'x');
    assert!(Tzif::parse(&bytes).is_none());
    let mut bytes = fixed(0, 0);
    bytes.push(0);
    assert!(Tzif::parse(&bytes).is_none()); // v1 requires EOF
}

#[test]
fn short_zone_files_distinguish_magic_from_fallback() {
    let temp = Temp::new();
    let path = temp.file("ShortZone");
    for size in 0..44 {
        let mut bytes = vec![0; size];
        fs::write(&path, &bytes).unwrap();
        assert_eq!(hour(&mut TzCache::default(), Some(&path), None).unwrap(), 0);
        if size >= 4 {
            bytes[..4].copy_from_slice(b"TZif");
            fs::write(&path, &bytes).unwrap();
            assert_eq!(
                hour(&mut TzCache::default(), Some(&path), None)
                    .unwrap_err()
                    .message,
                "local time unavailable"
            );
        }
    }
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
fn non_utf8_normalized_key_reuses_zone_when_tzdir_changes() {
    use std::os::unix::ffi::OsStrExt;

    let a = Temp::new();
    let b = Temp::new();
    let name = OsStr::from_bytes(b"Zone-\xff");
    fs::write(a.0.join(name), fixed(0, 3600)).unwrap();
    fs::write(b.0.join(name), fixed(0, 7200)).unwrap();
    let mut cache = TzCache::default();
    assert_eq!(
        hour_os(&mut cache, Some(name), Some(a.0.as_os_str())).unwrap(),
        1
    );
    assert_eq!(
        hour_os(
            &mut cache,
            Some(OsStr::from_bytes(b":Zone-\xff")),
            Some(b.0.as_os_str())
        )
        .unwrap(),
        1
    );
    // A different normalized key resolves the file in the new TZDIR.
    assert_eq!(
        hour_os(
            &mut cache,
            Some(OsStr::from_bytes(b"./Zone-\xff")),
            Some(b.0.as_os_str())
        )
        .unwrap(),
        2
    );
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
