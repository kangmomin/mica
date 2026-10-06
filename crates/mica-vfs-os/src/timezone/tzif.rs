//! TZif v1–v4 parser: RFC 8536/9636 §§3.1–3.3.
//! https://www.rfc-editor.org/rfc/rfc9636.html#section-3
//! Leap-table relaxations (truncation and expiration) follow the approved plan
//! and O2 observations for every version, not only v4.
use super::{civil, posix::Posix};
use mica_types::datetime::LocalTime;
use std::io::{self, Read};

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
// Fixed stack storage keeps blocks and newline-delimited footers
// bounded to 4 KiB of input at a time, including arbitrarily long POSIX names.
struct Reader<R> {
    input: R,
    bytes: [u8; 4096],
    pos: usize,
    len: usize,
    failed: bool,
}
impl<R: Read> Reader<R> {
    fn new(input: R) -> Self {
        Self {
            input,
            bytes: [0; 4096],
            pos: 0,
            len: 0,
            failed: false,
        }
    }
    fn byte(&mut self) -> Option<u8> {
        if self.failed {
            return None;
        }
        while self.pos == self.len {
            match self.input.read(&mut self.bytes) {
                Ok(0) => return None,
                Ok(n) => {
                    self.pos = 0;
                    self.len = n;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    self.failed = true;
                    return None;
                }
            }
        }
        let byte = *self.bytes.get(self.pos)?;
        self.pos += 1;
        Some(byte)
    }
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let mut out = [0; N];
        for byte in &mut out {
            *byte = self.byte()?;
        }
        Some(out)
    }
    fn at_end(&mut self) -> bool {
        self.byte().is_none() && !self.failed
    }
    fn int(&mut self) -> Option<i32> {
        Some(i32::from_be_bytes(self.take()?))
    }
    fn time(&mut self, wide: bool) -> Option<i64> {
        if wide {
            Some(i64::from_be_bytes(self.take()?))
        } else {
            self.int().map(i64::from)
        }
    }
}
struct Header {
    version: u8,
    counts: [usize; 6],
}
impl Header {
    fn parse(bytes: &[u8; 44]) -> Option<Self> {
        let mut r = Reader::new(bytes.as_slice());
        if &r.take::<4>()? != b"TZif" {
            return None;
        }
        let version = r.byte()?;
        if !matches!(version, 0 | b'2' | b'3' | b'4') {
            return None;
        }
        if r.take::<15>()?.iter().any(|&b| b != 0) {
            return None;
        }
        let mut counts = [0_usize; 6];
        for count in &mut counts {
            *count = usize::try_from(r.int()?).ok()?;
        }
        let [ut_count, std_count, _, _, type_count, char_count] = counts;
        if !(1..=256).contains(&type_count)
            || char_count == 0
            || (ut_count != 0 && ut_count != type_count)
            || (std_count != 0 && std_count != type_count)
        {
            return None;
        }
        Some(Self { version, counts })
    }
    fn length(&self, wide: bool) -> Option<usize> {
        let [
            ut_count,
            std_count,
            leap_count,
            time_count,
            type_count,
            char_count,
        ] = self.counts;
        let time_size: usize = if wide { 8 } else { 4 };
        time_count
            .checked_mul(time_size + 1)?
            .checked_add(type_count.checked_mul(6)?)?
            .checked_add(char_count)?
            .checked_add(leap_count.checked_mul(time_size + 4)?)?
            .checked_add(std_count)?
            .checked_add(ut_count)
    }
}
impl Tzif {
    #[cfg(test)]
    pub(super) fn parse(mut bytes: &[u8]) -> Option<Self> {
        let mut header = [0; 44];
        bytes.read_exact(&mut header).ok()?;
        let remaining = u64::try_from(bytes.len()).ok()?;
        Self::read(&mut bytes, &header, Some(remaining))
    }
    pub(super) fn read(
        input: &mut impl Read,
        bytes: &[u8; 44],
        remaining: Option<u64>,
    ) -> Option<Self> {
        let mut header = Header::parse(bytes)?;
        let wide = header.version != 0;
        let first_length = u64::try_from(header.length(false)?).ok()?;
        if remaining.is_some_and(|available| first_length > available) {
            return None;
        }
        if wide {
            // Validate the discarded v1 block with the very same checks, but
            // without allocating either its raw data or its decoded tables.
            let mut first = Reader::new(input.by_ref().take(first_length));
            Self::block(&mut first, &header, false, false)?;
            let mut second = [0; 44];
            input.read_exact(&mut second).ok()?;
            let next = Header::parse(&second)?;
            if next.version != header.version {
                return None;
            }
            header = next;
        }
        let length = u64::try_from(header.length(wide)?).ok()?;
        let declared = if wide {
            first_length.checked_add(44)?.checked_add(length)?
        } else {
            length
        };
        // Reject truncated declarations before reserving decoded tables.
        if remaining.is_some_and(|available| declared > available) {
            return None;
        }
        // Decode directly from the bounded input, without a raw-block copy.
        // All variable-sized decoded-table allocations remain fallible.
        let mut block = Reader::new(input.by_ref().take(length));
        let mut zone = Self::block(&mut block, &header, wide, true)?;
        let mut tail = Reader::new(input);
        if wide {
            if tail.byte()? != b'\n' {
                return None;
            }
            let mut closed = false;
            let mut footer = std::iter::from_fn(|| tail.byte())
                .take_while(|&c| {
                    closed = c == b'\n';
                    !closed
                })
                .peekable();
            if footer.peek().is_some() {
                zone.footer = Some(Posix::parse_iter(footer)?);
            }
            if !closed {
                return None;
            }
        }
        tail.at_end().then_some(zone)
    }
    fn block(r: &mut Reader<impl Read>, header: &Header, wide: bool, retain: bool) -> Option<Self> {
        let [
            ut_count,
            std_count,
            leap_count,
            time_count,
            type_count,
            char_count,
        ] = header.counts;
        let mut transitions = Vec::new();
        if retain {
            transitions.try_reserve_exact(time_count).ok()?;
        }
        let mut previous = None;
        for _ in 0..time_count {
            let t = r.time(wide)?;
            if previous.is_some_and(|p| p >= t) {
                return None;
            }
            previous = Some(t);
            if retain {
                transitions.push(t);
            }
        }
        let mut transition_types = Vec::new();
        if retain {
            transition_types.try_reserve_exact(time_count).ok()?;
        }
        for _ in 0..time_count {
            let idx = r.byte()?;
            if usize::from(idx) >= type_count {
                return None;
            }
            if retain {
                transition_types.push(idx);
            }
        }
        let mut types = Vec::new();
        if retain {
            types.try_reserve_exact(type_count).ok()?;
        }
        let mut last_abbreviation = 0;
        for _ in 0..type_count {
            let offset = r.int()?;
            let dst = r.byte()?;
            let index = usize::from(r.byte()?);
            if offset == i32::MIN || dst > 1 || index >= char_count {
                return None;
            }
            if retain {
                types.push(LocalType {
                    offset,
                    dst: dst != 0,
                });
            }
            last_abbreviation = last_abbreviation.max(index);
        }
        // Every referenced suffix contains a NUL iff the last NUL is at or
        // after the greatest referenced index. No character-table copy needed.
        let mut last_nul = None;
        for i in 0..char_count {
            if r.byte()? == 0 {
                last_nul = Some(i);
            }
        }
        if last_nul.is_none_or(|i| i < last_abbreviation) {
            return None;
        }
        let mut leaps: Vec<(i64, i32)> = Vec::new();
        if retain {
            leaps.try_reserve_exact(leap_count).ok()?;
        }
        let mut previous = None;
        for i in 0..leap_count {
            let t = r.time(wide)?;
            let correction = r.int()?;
            if let Some((last_t, last_c)) = previous {
                let elapsed = t.checked_sub(last_t)?;
                let change = i64::from(correction) - i64::from(last_c);
                let expiration = change == 0 && i + 1 == leap_count;
                if elapsed <= 0 || (!expiration && (change.abs() != 1 || elapsed < 2_419_199)) {
                    return None;
                }
            } else if t < 0 {
                return None;
            }
            previous = Some((t, correction));
            if retain {
                leaps.push((t, correction));
            }
        }
        let mut std_flags = [0; 256];
        for flag in std_flags.iter_mut().take(std_count) {
            *flag = r.byte()?;
            if *flag > 1 {
                return None;
            }
        }
        for i in 0..ut_count {
            let ut = r.byte()?;
            if ut > 1 || (ut == 1 && std_flags.get(i).copied().unwrap_or(0) != 1) {
                return None;
            }
        }
        Some(Self {
            transitions,
            transition_types,
            types,
            leaps,
            footer: None,
        })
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
