//! TZif v1–v4 parser: RFC 8536/9636 §§3.1–3.3.
//! https://www.rfc-editor.org/rfc/rfc9636.html#section-3
//! Leap-table relaxations (truncation and expiration) follow the approved plan
//! and O2 observations for every version, not only v4.
use super::{civil, posix::Posix};
use mica_types::datetime::LocalTime;

#[derive(Debug)]
struct LocalType {
    offset: i32,
    dst: bool,
}
#[derive(Debug)]
pub(super) struct Tzif {
    transitions: Vec<i64>,
    transition_types: Vec<u8>,
    types: Vec<LocalType>,
    leaps: Vec<(i64, i32)>,
    footer: Option<Posix>,
}
struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        let out = self.bytes.get(self.pos..end)?;
        self.pos = end;
        Some(out)
    }
    fn int(&mut self) -> Option<i32> {
        Some(i32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }
    fn time(&mut self, wide: bool) -> Option<i64> {
        if wide {
            Some(i64::from_be_bytes(self.take(8)?.try_into().ok()?))
        } else {
            self.int().map(i64::from)
        }
    }
}
impl Tzif {
    pub(super) fn parse(bytes: &[u8]) -> Option<Self> {
        let mut r = Reader { bytes, pos: 0 };
        let (version, mut zone) = Self::block(&mut r, false)?;
        if version != 0 {
            // The first block has been validated; only the 64-bit block is used.
            // Release its decoded tables before allocating the second block.
            drop(zone);
            let (second_version, second) = Self::block(&mut r, true)?;
            if second_version != version {
                return None;
            }
            zone = second;
            let footer = r.bytes.get(r.pos..)?;
            let inner = footer.strip_prefix(b"\n")?.strip_suffix(b"\n")?;
            if !inner.is_empty() {
                zone.footer = Some(Posix::parse(inner)?);
            }
        } else if r.pos != bytes.len() {
            return None;
        }
        Some(zone)
    }
    fn block(r: &mut Reader<'_>, wide: bool) -> Option<(u8, Self)> {
        if r.take(4)? != b"TZif" {
            return None;
        }
        let version = *r.take(1)?.first()?;
        if !matches!(version, 0 | b'2' | b'3' | b'4') {
            return None;
        }
        if r.take(15)?.iter().any(|&b| b != 0) {
            return None;
        }
        let mut counts = [0_usize; 6];
        for count in &mut counts {
            *count = usize::try_from(r.int()?).ok()?;
        }
        let [
            ut_count,
            std_count,
            leap_count,
            time_count,
            type_count,
            char_count,
        ] = counts;
        if !(1..=256).contains(&type_count)
            || char_count == 0
            || (ut_count != 0 && ut_count != type_count)
            || (std_count != 0 && std_count != type_count)
        {
            return None;
        }
        let time_size: usize = if wide { 8 } else { 4 };
        let length = time_count
            .checked_mul(time_size + 1)?
            .checked_add(type_count.checked_mul(6)?)?
            .checked_add(char_count)?
            .checked_add(leap_count.checked_mul(time_size + 4)?)?
            .checked_add(std_count)?
            .checked_add(ut_count)?;
        r.bytes.get(r.pos..r.pos.checked_add(length)?)?;
        let mut transitions = Vec::new();
        transitions.try_reserve_exact(time_count).ok()?;
        let mut previous = None;
        for _ in 0..time_count {
            let t = r.time(wide)?;
            if previous.is_some_and(|p| p >= t) {
                return None;
            }
            previous = Some(t);
            transitions.push(t);
        }
        let indices = r.take(time_count)?;
        let mut transition_types = Vec::new();
        transition_types.try_reserve_exact(time_count).ok()?;
        for &idx in indices {
            if usize::from(idx) >= type_count {
                return None;
            }
            transition_types.push(idx);
        }
        let mut types = Vec::new();
        types.try_reserve_exact(type_count).ok()?;
        let mut abbreviations = Vec::new();
        abbreviations.try_reserve_exact(type_count).ok()?;
        for _ in 0..type_count {
            let offset = r.int()?;
            let dst = *r.take(1)?.first()?;
            let index = usize::from(*r.take(1)?.first()?);
            if offset == i32::MIN || dst > 1 || index >= char_count {
                return None;
            }
            types.push(LocalType {
                offset,
                dst: dst != 0,
            });
            abbreviations.push(index);
        }
        let chars = r.take(char_count)?;
        for idx in abbreviations {
            if !chars.get(idx..)?.contains(&0) {
                return None;
            }
        }
        let mut leaps: Vec<(i64, i32)> = Vec::new();
        leaps.try_reserve_exact(leap_count).ok()?;
        for i in 0..leap_count {
            let t = r.time(wide)?;
            let correction = r.int()?;
            if let Some(&(last_t, last_c)) = leaps.last() {
                let elapsed = t.checked_sub(last_t)?;
                let change = i64::from(correction) - i64::from(last_c);
                let expiration = change == 0 && i + 1 == leap_count;
                if elapsed <= 0 || (!expiration && (change.abs() != 1 || elapsed < 2_419_199)) {
                    return None;
                }
            } else if t < 0 {
                return None;
            }
            leaps.push((t, correction));
        }
        let std_flags = r.take(std_count)?;
        let ut_flags = r.take(ut_count)?;
        if std_flags.iter().chain(ut_flags).any(|&f| f > 1) {
            return None;
        }
        for (i, &ut) in ut_flags.iter().enumerate() {
            if ut == 1 && std_flags.get(i).copied().unwrap_or(0) != 1 {
                return None;
            }
        }
        Some((
            version,
            Self {
                transitions,
                transition_types,
                types,
                leaps,
                footer: None,
            },
        ))
    }
    pub(super) fn local_time(&self, t: i64) -> Option<LocalTime> {
        let n = self.transitions.partition_point(|&time| time <= t);
        let offset = if n == 0 {
            self.types
                .iter()
                .find(|ty| !ty.dst)
                .or_else(|| self.types.first())?
                .offset
        } else if n == self.transitions.len()
            && t >= *self.transitions.last()?
            && self.footer.is_some()
        {
            self.footer.as_ref()?.offset(t)?
        } else {
            self.types
                .get(usize::from(*self.transition_types.get(n - 1)?))?
                .offset
        };
        let n = self.leaps.partition_point(|&(time, _)| time <= t);
        let (correction, hit) = if n == 0 {
            (0, false)
        } else {
            let &(time, correction) = self.leaps.get(n - 1)?;
            let previous = if n == 1 { 0 } else { self.leaps.get(n - 2)?.1 };
            (correction, t == time && correction > previous)
        };
        let mut result = civil(
            t.checked_add(i64::from(offset))?
                .checked_sub(i64::from(correction))?,
        )?;
        // A positive leap increments the decomposed second, not necessarily to 60.
        // O2: UTC/+30/-30 offsets at 1483228800 with correction 1 -> 60/30/30.
        if hit {
            result.second += 1;
        }
        Some(result)
    }
}
