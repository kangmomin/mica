//! POSIX.1-2024, Base Definitions 8.3 TZ: complete strings only.
//! https://pubs.opengroup.org/onlinepubs/9799919799/basedefs/V1_chap08.html
//! Parsing/transition arithmetic is independent of host libc implementations.
use super::{civil, days_from_civil, leap_year};
use std::iter::Peekable;

#[derive(Clone, Debug)]
pub(super) struct Posix {
    standard: i32, // seconds east of UTC (opposite to the TZ string's sign)
    daylight: Option<(i32, Rule, Rule)>,
}
#[derive(Clone, Debug)]
struct Rule {
    day: Day,
    seconds: i32,
}
#[derive(Clone, Debug)]
enum Day {
    Julian(i32),
    Ordinal(i32),
    MonthWeek(i32, i32, i32),
}

struct Parser<I: Iterator<Item = u8>> {
    bytes: Peekable<I>,
}
impl<I: Iterator<Item = u8>> Parser<I> {
    fn take(&mut self, c: u8) -> bool {
        if self.bytes.peek() == Some(&c) {
            self.bytes.next();
            true
        } else {
            false
        }
    }
    fn name(&mut self) -> Option<()> {
        let quoted = self.take(b'<');
        let mut length = 0_usize;
        while self.bytes.peek().is_some_and(|c| {
            c.is_ascii_alphabetic() || (quoted && (c.is_ascii_digit() || matches!(c, b'+' | b'-')))
        }) {
            self.bytes.next();
            length = (length + 1).min(3);
        }
        if length < 3 || (quoted && !self.take(b'>')) {
            return None;
        }
        Some(())
    }
    fn number(&mut self, min_digits: usize, max_digits: usize, max: i32) -> Option<i32> {
        let mut digits = 0_usize;
        let mut n = 0_i32;
        while let Some(c) = self.bytes.peek().filter(|c| c.is_ascii_digit()) {
            n = n.checked_mul(10)?.checked_add(i32::from(*c - b'0'))?;
            self.bytes.next();
            digits = digits.saturating_add(1);
        }
        ((min_digits..=max_digits).contains(&digits) && n <= max).then_some(n)
    }
    fn clock(&mut self, transition: bool) -> Option<i32> {
        let sign = if self.take(b'-') {
            -1
        } else {
            self.take(b'+');
            1
        };
        let hours = self.number(
            1,
            if transition { 3 } else { 2 },
            if transition { 167 } else { 24 },
        )?;
        let minutes = if self.take(b':') {
            self.number(2, 2, 59)?
        } else {
            0
        };
        let seconds = if self.take(b':') {
            self.number(2, 2, 59)?
        } else {
            0
        };
        Some(sign * (hours * 3600 + minutes * 60 + seconds))
    }
    fn rule(&mut self) -> Option<Rule> {
        let day = if self.take(b'J') {
            let n = self.number(1, usize::MAX, 365)?;
            if n == 0 {
                return None;
            }
            Day::Julian(n)
        } else if self.take(b'M') {
            let m = self.number(1, usize::MAX, 12)?;
            if m == 0 || !self.take(b'.') {
                return None;
            }
            let w = self.number(1, usize::MAX, 5)?;
            if w == 0 || !self.take(b'.') {
                return None;
            }
            Day::MonthWeek(m, w, self.number(1, usize::MAX, 6)?)
        } else {
            Day::Ordinal(self.number(1, usize::MAX, 365)?)
        };
        let seconds = if self.take(b'/') {
            self.clock(true)?
        } else {
            7200
        };
        Some(Rule { day, seconds })
    }
}
impl Posix {
    pub(super) fn utc() -> Self {
        Self {
            standard: 0,
            daylight: None,
        }
    }
    pub(super) fn parse(bytes: &[u8]) -> Option<Self> {
        Self::parse_iter(bytes.iter().copied())
    }
    // TZif footers use the same grammar without retaining names or arbitrarily
    // long rule-number leading zeroes. No footer-length restriction is needed.
    pub(super) fn parse_iter(bytes: impl Iterator<Item = u8>) -> Option<Self> {
        let mut p = Parser {
            bytes: bytes.peekable(),
        };
        p.name()?;
        let standard = -p.clock(false)?;
        if p.bytes.peek().is_none() {
            return Some(Self {
                standard,
                daylight: None,
            });
        }
        p.name()?;
        let daylight = if p.bytes.peek() == Some(&b',') {
            standard + 3600
        } else {
            -p.clock(false)?
        };
        if !p.take(b',') {
            return None;
        }
        let start = p.rule()?;
        if !p.take(b',') {
            return None;
        }
        let end = p.rule()?;
        if p.bytes.peek().is_some() {
            return None;
        }
        Some(Self {
            standard,
            daylight: Some((daylight, start, end)),
        })
    }
    /// The v6 plan's observed libc fallback: UTC only when the standard name
    /// or offset cannot even be read. Readable but non-POSIX values are errors.
    pub(super) fn unreadable_name_or_offset(bytes: &[u8]) -> bool {
        let mut p = Parser {
            bytes: bytes.iter().copied().peekable(),
        };
        if p.name().is_none() {
            return true;
        }
        if matches!(p.bytes.peek(), Some(b'+' | b'-')) {
            p.bytes.next();
            while p
                .bytes
                .peek()
                .is_some_and(|c| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 11 | 12))
            {
                p.bytes.next();
            }
            if matches!(p.bytes.peek(), Some(b'+' | b'-')) {
                p.bytes.next();
            }
        }
        !p.bytes.peek().is_some_and(u8::is_ascii_digit)
    }
    pub(super) fn offset(&self, t: i64) -> Option<i32> {
        let Some((daylight, start, end)) = &self.daylight else {
            return Some(self.standard);
        };
        let year = civil(t)?.year;
        let start = start.transition(year, self.standard);
        let end = end.transition(year, *daylight);
        let dst = if start < end {
            t >= start && t < end
        } else if start > end {
            t < end || t >= start
        } else {
            false
        };
        Some(if dst { *daylight } else { self.standard })
    }
}
impl Rule {
    fn transition(&self, year: i32, before: i32) -> i64 {
        let jan1 = days_from_civil(year, 1, 1);
        let day = match self.day {
            Day::Julian(n) => i64::from(n - 1 + i32::from(n >= 60 && leap_year(year))),
            Day::Ordinal(n) => i64::from(n),
            Day::MonthWeek(m, w, d) => {
                let first = days_from_civil(year, m, 1);
                let weekday = (first + 4).rem_euclid(7);
                let mut n = (i64::from(d) - weekday).rem_euclid(7) + i64::from(w - 1) * 7;
                let next = if m == 12 {
                    days_from_civil(year, 12, 1) + 31
                } else {
                    days_from_civil(year, m + 1, 1)
                };
                if n >= next - first {
                    n -= 7;
                }
                first - jan1 + n
            }
        };
        (jan1 + day) * 86400 + i64::from(self.seconds) - i64::from(before)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn complete_posix_grammar_and_utc_fallback_boundary() {
        for s in [
            "UTC0",
            "<+0330>-3:30",
            "<A+B>5",
            "ABC24:59:59",
            "ABC-24",
            "ABC0:59:59",
            "EST5EDT,M3.2.0,M11.1.0",
            "ABC0DEF,J60/-167,J300/167:59:59",
            "ABC0DEF,0,365",
        ] {
            assert!(Posix::parse(s.as_bytes()).is_some(), "{s}");
        }
        for s in [
            "ABC25",
            "ABC005",
            "ABC5:3:3",
            "ABC++5",
            "ABC+ 5",
            "ABC5x",
            "ABC5 ",
            "ABC5:",
            "ABC5DEF",
            "ABC5D",
            "ABC5DEF,366,0",
            "ABC5DEF,J0,J365",
            "ABC5DEF,M13.1.0,M11.1.0",
            "ABC5DEF,M3.0.0,M11.1.0",
            "ABC5DEF,M3.2.0/168,M11.1.0",
            "ABC5DEF,M3.2.0/2:60,M11.1.0",
        ] {
            assert!(Posix::parse(s.as_bytes()).is_none(), "{s}");
            assert!(!Posix::unreadable_name_or_offset(s.as_bytes()), "{s}");
        }
        for s in [
            "UTC",
            "Z",
            "abc",
            "Nowhere/City",
            "/etc/passwd",
            "AB5",
            "<A1>5",
            "<ABC>",
            "ABC+",
            "ABC:5",
            "ABC +5",
            " ABC5",
            "ÄBC5",
            "5",
            "ABC+x5",
            "ABC+ x",
            "ABC+ - 5",
            "ABC+-+5",
            "ABC+\u{a0}5",
        ] {
            assert!(Posix::unreadable_name_or_offset(s.as_bytes()), "{s}");
        }
    }
    #[test]
    fn extreme_host_seconds_never_overflow_calendar_arithmetic() {
        let tz = Posix::parse(b"ABC0DEF,M12.5.0,M1.1.0").unwrap();
        assert_eq!(tz.offset(i64::MIN), None);
        assert_eq!(tz.offset(i64::MAX), None);
        assert!(
            tz.offset(days_from_civil(i32::MAX, 12, 31) * 86400)
                .is_some()
        );
    }

    #[test]
    fn dst_rules_include_southern_equal_and_calendar_cases() {
        let jan = days_from_civil(2024, 1, 15) * 86400 + 43200;
        let jul = days_from_civil(2024, 7, 15) * 86400 + 43200;
        for (tz, winter, summer) in [
            ("EST5EDT,M3.2.0,M11.1.0", -18000, -14400),
            ("AEST-10AEDT-11,M10.1.0,M4.1.0/3", 39600, 36000),
            ("ABC5DEF,M3.2.0/2,M3.2.0/3", -18000, -18000),
            ("ABC0DEF,J60,J300", 0, 3600),
            ("ABC0DEF,60,300", 0, 3600),
        ] {
            let tz = Posix::parse(tz.as_bytes()).unwrap();
            assert_eq!(tz.offset(jan), Some(winter));
            assert_eq!(tz.offset(jul), Some(summer));
        }
        let t = days_from_civil(2024, 3, 10) * 86400 + 7 * 3600;
        let tz = Posix::parse(b"EST5EDT,M3.2.0,M11.1.0").unwrap();
        assert_eq!(tz.offset(t - 1), Some(-18000));
        assert_eq!(tz.offset(t), Some(-14400));
    }
}
