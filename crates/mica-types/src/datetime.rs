//! SQLite 3.45.1 date.c, ported from the public-domain sqlite3.c:24103–25729.
//! Calendar state and floating-point operation order deliberately follow that source.
//! All clock and local-time access goes through `FunctionContext`.
use crate::{
    Result, Value,
    convert::{format_float, parse_real, text_bytes},
    functions::{FunctionContext, error, too_big},
};

/// Civil fields returned by the host's local-time service (SQLite's struct tm).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    /// Gregorian year (tm_year + 1900).
    pub year: i32,
    /// Month, 1 through 12.
    pub month: u8,
    /// Day of month, 1 through 31.
    pub day: u8,
    /// Hour, 0 through 23.
    pub hour: u8,
    /// Minute, 0 through 59.
    pub minute: u8,
    /// Second, 0 through 60; 60 denotes a positive leap second.
    pub second: u8,
}

/// Runtime expression restriction used by sqlite3NotPureFunc (sqlite3.c:89660).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DateTimeContext {
    /// SELECT, DEFAULT, or another unrestricted expression.
    #[default]
    Normal,
    /// A CHECK constraint.
    Check,
    /// An index expression or partial-index predicate.
    Index,
    /// A generated column.
    GeneratedColumn,
}

const DAY_MS: i64 = 86_400_000;
const UNIX_EPOCH_MS: i64 = 210_866_760_000_000;
const MAX_JD: i64 = 464_269_060_799_999;

// date.c uses C casts, whose out-of-range/nonfinite behavior is undefined by C.
// The pinned O2 SQLite 3.45.1 x86-64 gcc build uses the integer-indefinite value
// (INT64_MIN / INT32_MIN). Rust's `as` saturates instead. Reproduce O2 explicitly,
// including on wasm. Upper bounds are exclusive: i64::MAX as f64 is 2^63.
// Observable cast sites include computeJD (sqlite3.c:24383), modifier remainders
// (25044-25053) and the time/datetime character extraction (25229,25282).
fn c_cast_f64_to_i64(value: f64) -> i64 {
    if (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&value) {
        value as i64
    } else {
        i64::MIN
    }
}
fn c_cast_f64_to_i32(value: f64) -> i32 {
    if (-2_147_483_648.0..2_147_483_648.0).contains(&value) {
        value as i32
    } else {
        i32::MIN
    }
}

// date/time/datetime extract characters with signed division and remainder,
// not decimal formatting (sqlite3.c:25213-25249,25275-25299,25321-25331).
// Negative HMS fields after an extreme clock wraps deliberately yield ASCII
// punctuation. The remainder is -9..=9, so the character is always valid ASCII.
fn digit(value: i32, divisor: i32) -> char {
    char::from((i32::from(b'0') + (value / divisor) % 10) as u8)
}

// sqlite3.c:24170–24187. Parsed civil fields must not be normalized eagerly.
#[derive(Clone, Copy, Default, Debug)]
struct DateTime {
    jd: i64,
    y: i32,
    month: i32,
    d: i32,
    h: i32,
    m: i32,
    tz: i32,
    s: f64,
    valid_jd: bool,
    raw_s: bool,
    valid_ymd: bool,
    valid_hms: bool,
    valid_tz: bool,
    tz_set: bool,
    is_error: bool,
    use_subsec: bool,
}

pub(crate) fn is_date_function(name: &str) -> bool {
    matches!(
        name,
        "date"
            | "time"
            | "datetime"
            | "julianday"
            | "unixepoch"
            | "strftime"
            | "timediff"
            | "current_date"
            | "current_time"
            | "current_timestamp"
    )
}

fn space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 11 | 12)
}
fn cstr(bytes: &[u8]) -> &[u8] {
    &bytes[..bytes.iter().position(|&c| c == 0).unwrap_or(bytes.len())]
}
fn number(bytes: &[u8], start: usize, len: usize, min: i32, max: i32) -> Option<i32> {
    let digits = bytes.get(start..start.checked_add(len)?)?;
    let mut n = 0;
    for &c in digits {
        if !c.is_ascii_digit() {
            return None;
        }
        n = n * 10 + i32::from(c - b'0');
    }
    (min..=max).contains(&n).then_some(n)
}
fn pure(name: &str, context: &dyn FunctionContext) -> Result<()> {
    // DFUNCTIONs use OP_Function, including in CHECK; PURE_DATE uses OP_PureFunc.
    // sqlite3.c:89660–89680, 107239–107258, 25710–25719.
    if name.starts_with("current_") {
        return Ok(());
    }
    let place = match context.date_time_context() {
        DateTimeContext::Normal => return Ok(()),
        DateTimeContext::Check => "a CHECK constraint",
        DateTimeContext::Index => "an index",
        DateTimeContext::GeneratedColumn => "a generated column",
    };
    Err(error(format!(
        "non-deterministic use of {name}() in {place}"
    )))
}

impl DateTime {
    fn fail(&mut self) {
        *self = Self {
            is_error: true,
            ..Self::default()
        };
    }
    fn clear_ymd_hms_tz(&mut self) {
        self.valid_ymd = false;
        self.valid_hms = false;
        self.valid_tz = false;
    }
    // computeJD, sqlite3.c:24363–24404. Integer divisions truncate toward zero.
    fn compute_jd(&mut self) {
        if self.valid_jd {
            return;
        }
        let (mut y, mut m, d) = if self.valid_ymd {
            (self.y, self.month, self.d)
        } else {
            (2000, 1, 1)
        };
        if !(-4713..=9999).contains(&y) || self.raw_s {
            self.fail();
            return;
        }
        if m <= 2 {
            y -= 1;
            m += 12;
        }
        let a = y / 100;
        let b = 2 - a + a / 4;
        let x1 = 36525 * (y + 4716) / 100;
        let x2 = 306001 * (m + 1) / 10000;
        self.jd = c_cast_f64_to_i64((f64::from(x1 + x2 + d + b) - 1524.5) * 86400000.0);
        self.valid_jd = true;
        if self.valid_hms {
            self.jd = self.jd.wrapping_add(
                (i64::from(self.h) * 3600000 + i64::from(self.m) * 60000)
                    .wrapping_add(c_cast_f64_to_i64(self.s * 1000.0 + 0.5)),
            );
            if self.valid_tz {
                self.jd = self.jd.wrapping_sub(i64::from(self.tz) * 60000);
                self.clear_ymd_hms_tz();
            }
        }
    }
    // computeYMD / computeHMS, sqlite3.c:24528–24570.
    fn compute_ymd(&mut self) {
        if self.valid_ymd {
            return;
        }
        if !self.valid_jd {
            self.y = 2000;
            self.month = 1;
            self.d = 1;
        } else if !(0..=MAX_JD).contains(&self.jd) {
            self.fail();
            return;
        } else {
            let z = ((self.jd + 43200000) / DAY_MS) as i32;
            let a = c_cast_f64_to_i32((f64::from(z) - 1867216.25) / 36524.25);
            let a = z + 1 + a - a / 4;
            let b = a + 1524;
            let c = c_cast_f64_to_i32((f64::from(b) - 122.1) / 365.25);
            let d = 36525 * (c & 32767) / 100;
            let e = c_cast_f64_to_i32(f64::from(b - d) / 30.6001);
            let x1 = c_cast_f64_to_i32(30.6001 * f64::from(e));
            self.d = b - d - x1;
            self.month = if e < 14 { e - 1 } else { e - 13 };
            self.y = if self.month > 2 { c - 4716 } else { c - 4715 };
        }
        self.valid_ymd = true;
    }
    fn compute_hms(&mut self) {
        if self.valid_hms {
            return;
        }
        self.compute_jd();
        let day_ms = (self.jd.wrapping_add(43200000) % DAY_MS) as i32;
        self.s = f64::from(day_ms % 60000) / 1000.0;
        let day_min = day_ms / 60000;
        self.m = day_min % 60;
        self.h = day_min / 60;
        self.raw_s = false;
        self.valid_hms = true;
    }
    fn compute_ymd_hms(&mut self) {
        self.compute_ymd();
        self.compute_hms();
    }
    // parseTimezone, sqlite3.c:24272–24301.
    fn parse_timezone(&mut self, mut z: &[u8]) -> bool {
        while z.first().is_some_and(|&c| space(c)) {
            z = &z[1..];
        }
        self.tz = 0;
        match z.first() {
            Some(b'+' | b'-') => {
                let sign = if z[0] == b'-' { -1 } else { 1 };
                let Some(h) = number(z, 1, 2, 0, 14) else {
                    return false;
                };
                let Some(m) = number(z, 4, 2, 0, 59) else {
                    return false;
                };
                if z.get(3) != Some(&b':') {
                    return false;
                }
                self.tz = sign * (h * 60 + m);
                z = &z[6..];
            }
            Some(b'Z' | b'z') => z = &z[1..],
            _ => return z.is_empty(),
        }
        self.tz_set = true;
        z.iter().all(|&c| space(c))
    }
    // parseHhMmSs, sqlite3.c:24314–24351. Keep every fractional digit.
    fn parse_hms(&mut self, z: &[u8]) -> bool {
        let Some(h) = number(z, 0, 2, 0, 24) else {
            return false;
        };
        let Some(m) = number(z, 3, 2, 0, 59) else {
            return false;
        };
        if z.get(2) != Some(&b':') {
            return false;
        }
        let mut pos = 5;
        let mut seconds = 0.0;
        if z.get(pos) == Some(&b':') {
            let Some(s) = number(z, pos + 1, 2, 0, 59) else {
                return false;
            };
            pos += 3;
            seconds = f64::from(s);
            if z.get(pos) == Some(&b'.') && z.get(pos + 1).is_some_and(u8::is_ascii_digit) {
                pos += 1;
                let (mut ms, mut scale) = (0.0, 1.0);
                while let Some(&c) = z.get(pos).filter(|c| c.is_ascii_digit()) {
                    ms = ms * 10.0 + f64::from(c) - f64::from(b'0');
                    scale *= 10.0;
                    pos += 1;
                }
                seconds += ms / scale;
            }
        }
        self.valid_jd = false;
        self.raw_s = false;
        self.valid_hms = true;
        self.h = h;
        self.m = m;
        self.s = seconds;
        if !self.parse_timezone(&z[pos..]) {
            return false;
        }
        self.valid_tz = self.tz != 0;
        true
    }
    // parseYyyyMmDd, sqlite3.c:24419–24440.
    fn parse_ymd(&mut self, mut z: &[u8]) -> bool {
        let negative = z.first() == Some(&b'-');
        if negative {
            z = &z[1..];
        }
        let Some(y) = number(z, 0, 4, 0, 14712) else {
            return false;
        };
        let Some(m) = number(z, 5, 2, 1, 12) else {
            return false;
        };
        let Some(d) = number(z, 8, 2, 1, 31) else {
            return false;
        };
        if z.get(4) != Some(&b'-') || z.get(7) != Some(&b'-') {
            return false;
        }
        z = &z[10..];
        while z.first().is_some_and(|&c| space(c) || c == b'T') {
            z = &z[1..];
        }
        if !self.parse_hms(z) {
            if !z.is_empty() {
                return false;
            }
            self.valid_hms = false;
        }
        self.valid_jd = false;
        self.valid_ymd = true;
        self.y = if negative { -y } else { y };
        self.month = m;
        self.d = d;
        if self.valid_tz {
            self.compute_jd();
        }
        true
    }
    // setDateTimeToCurrent / setRawDateNumber, sqlite3.c:24442–24464.
    fn set_current(&mut self, name: &str, context: &dyn FunctionContext) -> Result<bool> {
        pure(name, context)?;
        self.jd = context.current_time().unwrap_or(0);
        self.valid_jd = self.jd > 0;
        Ok(self.valid_jd)
    }
    fn set_raw(&mut self, r: f64) {
        self.s = r;
        self.raw_s = true;
        if (0.0..5373484.5).contains(&r) {
            self.jd = c_cast_f64_to_i64(r * 86400000.0 + 0.5);
            self.valid_jd = true;
        }
    }
    // parseDateOrTime, sqlite3.c:24489–24504.
    fn parse(&mut self, z: &[u8], name: &str, context: &dyn FunctionContext) -> Result<bool> {
        if self.parse_ymd(z) || self.parse_hms(z) {
            return Ok(true);
        }
        if z.eq_ignore_ascii_case(b"now") {
            return self.set_current(name, context);
        }
        let r = parse_real(z);
        if r.kind > 0 {
            self.set_raw(r.value);
            return Ok(true);
        }
        if z.eq_ignore_ascii_case(b"subsec") || z.eq_ignore_ascii_case(b"subsecond") {
            self.use_subsec = true;
            return self.set_current(name, context);
        }
        Ok(false)
    }
    // toLocaltime, sqlite3.c:24672–24720. This is SQLite's Y%4 mapping, not a
    // search for a matching weekday year. Even 2100-02-29 is observable here.
    fn apply_localtime(&mut self, context: &dyn FunctionContext) -> Result<()> {
        self.compute_jd();
        let (t, diff) = if self.jd < UNIX_EPOCH_MS || self.jd > 213_014_145_600_000 {
            let mut x = *self;
            x.compute_ymd_hms();
            let diff = (2000 + x.y % 4) - x.y;
            x.y += diff;
            x.valid_jd = false;
            x.compute_jd();
            (x.jd / 1000 - UNIX_EPOCH_MS / 1000, diff)
        } else {
            (self.jd / 1000 - UNIX_EPOCH_MS / 1000, 0)
        };
        let local = context
            .local_time(t)
            .map_err(|_| error("local time unavailable"))?;
        self.y = local
            .year
            .checked_sub(diff)
            .ok_or_else(|| error("local time unavailable"))?;
        self.month = i32::from(local.month);
        self.d = i32::from(local.day);
        self.h = i32::from(local.hour);
        self.m = i32::from(local.minute);
        self.s = f64::from(local.second) + (self.jd % 1000) as f64 * 0.001;
        self.valid_ymd = true;
        self.valid_hms = true;
        self.valid_jd = false;
        self.raw_s = false;
        self.valid_tz = false;
        self.is_error = false;
        Ok(())
    }
    // autoAdjustDate, sqlite3.c:24749–24760.
    fn auto_adjust(&mut self) {
        if !self.raw_s || self.valid_jd {
            self.raw_s = false;
        } else if (-210866760000.0..=253402300799.0).contains(&self.s) {
            let r = self.s * 1000.0 + 210866760000000.0;
            self.clear_ymd_hms_tz();
            self.jd = c_cast_f64_to_i64(r + 0.5);
            self.valid_jd = true;
            self.raw_s = false;
        }
    }
    // parseModifier, sqlite3.c:24788–25107.
    fn modifier(
        &mut self,
        z: &[u8],
        idx: usize,
        name: &str,
        context: &dyn FunctionContext,
    ) -> Result<bool> {
        if z.eq_ignore_ascii_case(b"auto") {
            if idx > 1 {
                return Ok(false);
            }
            self.auto_adjust();
            return Ok(true);
        }
        if z.eq_ignore_ascii_case(b"julianday") {
            if idx > 1 || !self.valid_jd || !self.raw_s {
                return Ok(false);
            }
            self.raw_s = false;
            return Ok(true);
        }
        if z.eq_ignore_ascii_case(b"unixepoch") && self.raw_s {
            if idx > 1 {
                return Ok(false);
            }
            let r = self.s * 1000.0 + 210866760000000.0;
            if !(0.0..464269060800000.0).contains(&r) {
                return Ok(false);
            }
            self.clear_ymd_hms_tz();
            self.jd = c_cast_f64_to_i64(r + 0.5);
            self.valid_jd = true;
            self.raw_s = false;
            return Ok(true);
        }
        if z.eq_ignore_ascii_case(b"localtime") {
            pure(name, context)?;
            self.apply_localtime(context)?;
            return Ok(true);
        }
        if z.eq_ignore_ascii_case(b"utc") {
            pure(name, context)?;
            if !self.tz_set {
                self.compute_jd();
                let orig = self.jd;
                let mut guess = orig;
                let mut err = 0;
                for _ in 0..4 {
                    guess = guess.wrapping_sub(err);
                    let mut new = Self {
                        jd: guess,
                        valid_jd: true,
                        ..Self::default()
                    };
                    new.apply_localtime(context)?;
                    new.compute_jd();
                    err = new.jd.wrapping_sub(orig);
                    if err == 0 {
                        break;
                    }
                }
                *self = Self {
                    jd: guess,
                    valid_jd: true,
                    tz_set: true,
                    ..Self::default()
                };
            }
            return Ok(true);
        }
        if z.get(..8)
            .is_some_and(|s| s.eq_ignore_ascii_case(b"weekday "))
        {
            let r = parse_real(&z[8..]);
            if r.kind <= 0
                || !(0.0..7.0).contains(&r.value)
                || r.value != f64::from(c_cast_f64_to_i32(r.value))
            {
                return Ok(false);
            }
            self.compute_ymd_hms();
            self.valid_tz = false;
            self.valid_jd = false;
            self.compute_jd();
            let n = c_cast_f64_to_i64(r.value);
            let mut day = (self.jd.wrapping_add(129600000) / DAY_MS) % 7;
            if day > n {
                day -= 7;
            }
            self.jd = self.jd.wrapping_add((n - day) * DAY_MS);
            self.clear_ymd_hms_tz();
            return Ok(true);
        }
        if z.eq_ignore_ascii_case(b"subsec") || z.eq_ignore_ascii_case(b"subsecond") {
            self.use_subsec = true;
            return Ok(true);
        }
        if z.get(..9)
            .is_some_and(|s| s.eq_ignore_ascii_case(b"start of "))
        {
            if !self.valid_jd && !self.valid_ymd && !self.valid_hms {
                return Ok(false);
            }
            self.compute_ymd();
            self.valid_hms = true;
            self.h = 0;
            self.m = 0;
            self.s = 0.0;
            self.raw_s = false;
            self.valid_tz = false;
            self.valid_jd = false;
            let part = &z[9..];
            if part.eq_ignore_ascii_case(b"month") {
                self.d = 1;
            } else if part.eq_ignore_ascii_case(b"year") {
                self.month = 1;
                self.d = 1;
            } else if !part.eq_ignore_ascii_case(b"day") {
                return Ok(false);
            }
            return Ok(true);
        }
        Ok(self.shift(z))
    }
    // Numeric and calendar/time shifts, sqlite3.c:24941–25107.
    fn shift(&mut self, z: &[u8]) -> bool {
        let Some(&z0) = z
            .first()
            .filter(|&&c| c == b'+' || c == b'-' || c.is_ascii_digit())
        else {
            return false;
        };
        let mut n = 1;
        while let Some(&c) = z.get(n) {
            if c == b':'
                || space(c)
                || (c == b'-' && matches!(n, 5 | 6) && number(z, 1, n - 1, 0, 14712).is_some())
            {
                break;
            }
            n += 1;
        }
        let parsed = parse_real(&z[..n]);
        if parsed.kind <= 0 {
            return false;
        }
        let mut r = parsed.value;
        let mut time = z;
        if z.get(n) == Some(&b'-') {
            if z0 != b'+' && z0 != b'-' {
                return false;
            }
            let Some(y) = number(z, 1, n - 1, 0, 14712) else {
                return false;
            };
            let Some(m) = number(z, n + 1, 2, 0, 11) else {
                return false;
            };
            let Some(d) = number(z, n + 4, 2, 0, 30) else {
                return false;
            };
            if z.get(n + 3) != Some(&b'-') {
                return false;
            }
            self.compute_ymd_hms();
            self.valid_jd = false;
            let sign = if z0 == b'-' { -1 } else { 1 };
            self.y += sign * y;
            self.month += sign * m;
            self.normalize_month();
            self.compute_jd();
            self.valid_hms = false;
            self.valid_ymd = false;
            self.jd = self.jd.wrapping_add(i64::from(sign * d) * DAY_MS);
            if z.len() == n + 6 {
                return true;
            }
            if !z.get(n + 6).is_some_and(|&c| space(c)) {
                return false;
            }
            time = &z[n + 7..];
            if number(time, 0, 2, 0, 24).is_none()
                || time.get(2) != Some(&b':')
                || number(time, 3, 2, 0, 59).is_none()
            {
                return false;
            }
            n = 2;
        }
        if time.get(n) == Some(&b':') {
            if !time[0].is_ascii_digit() {
                time = &time[1..];
            }
            let mut tx = Self::default();
            if !tx.parse_hms(time) {
                return false;
            }
            tx.compute_jd();
            tx.jd = tx.jd.wrapping_sub(43200000);
            tx.jd -= (tx.jd / DAY_MS) * DAY_MS;
            if z0 == b'-' {
                tx.jd = -tx.jd;
            }
            self.compute_jd();
            self.clear_ymd_hms_tz();
            self.jd = self.jd.wrapping_add(tx.jd);
            return true;
        }
        let mut unit = &z[n..];
        while unit.first().is_some_and(|&c| space(c)) {
            unit = &unit[1..];
        }
        if !(3..=10).contains(&unit.len()) {
            return false;
        }
        if unit.last().is_some_and(|c| c.eq_ignore_ascii_case(&b's')) {
            unit = &unit[..unit.len() - 1];
        }
        self.compute_jd();
        let rounder = if r < 0.0 { -0.5 } else { 0.5 };
        // Limits and multipliers are float32 in date.c:24732–24739.
        let types: &[(&[u8], f32, f32)] = &[
            (b"second", 4.6427e14, 1.0),
            (b"minute", 7.7379e12, 60.0),
            (b"hour", 1.2897e11, 3600.0),
            (b"day", 5373485.0, 86400.0),
            (b"month", 176546.0, 2592000.0),
            (b"year", 14713.0, 31536000.0),
        ];
        let mut ok = false;
        for &(name, limit, multiplier) in types {
            if !(unit.eq_ignore_ascii_case(name) && r > -f64::from(limit) && r < f64::from(limit)) {
                continue;
            }
            if name == b"month" || name == b"year" {
                self.compute_ymd_hms();
                if name == b"month" {
                    self.month += c_cast_f64_to_i32(r);
                    self.normalize_month();
                } else {
                    self.y += c_cast_f64_to_i32(r);
                }
                self.valid_jd = false;
                r -= f64::from(c_cast_f64_to_i32(r));
            }
            self.compute_jd();
            // date.c:25095 can accumulate more than i64 across modifiers. Use
            // explicit two's-complement arithmetic, then isDate's final range
            // check, preserving O2 without debug-build overflow panics.
            self.jd = self.jd.wrapping_add(c_cast_f64_to_i64(
                r * 1000.0 * f64::from(multiplier) + rounder,
            ));
            ok = true;
            break;
        }
        self.clear_ymd_hms_tz();
        ok
    }
    fn normalize_month(&mut self) {
        let x = if self.month > 0 {
            (self.month - 1) / 12
        } else {
            (self.month - 12) / 12
        };
        self.y += x;
        self.month -= x * 12;
    }
    fn date_text(&self) -> String {
        let y = self.y.wrapping_abs();
        format!(
            "{}{}{}{}{}-{}{}-{}{}",
            if self.y < 0 { "-" } else { "" },
            digit(y, 1000),
            digit(y, 100),
            digit(y, 10),
            digit(y, 1),
            digit(self.month, 10),
            digit(self.month, 1),
            digit(self.d, 10),
            digit(self.d, 1),
        )
    }
    fn time_text(&self) -> String {
        let mut text = format!(
            "{}{}:{}{}:",
            digit(self.h, 10),
            digit(self.h, 1),
            digit(self.m, 10),
            digit(self.m, 1),
        );
        if self.use_subsec {
            let s = c_cast_f64_to_i32(self.s * 1000.0 + 0.5);
            text.extend([
                digit(s, 10000),
                digit(s, 1000),
                '.',
                digit(s, 100),
                digit(s, 10),
                digit(s, 1),
            ]);
        } else {
            let s = c_cast_f64_to_i32(self.s);
            text.extend([digit(s, 10), digit(s, 1)]);
        }
        text
    }
}

// isDate, sqlite3.c:25121–25156. NULL stops date processing, not argument evaluation.
fn is_date(args: &[Value], name: &str, context: &dyn FunctionContext) -> Result<Option<DateTime>> {
    let mut p = DateTime::default();
    let Some(first) = args.first() else {
        return Ok(p.set_current(name, context)?.then_some(p));
    };
    match first {
        Value::Integer(i) => p.set_raw(*i as f64),
        Value::Real(r) => p.set_raw(*r),
        Value::Null => return Ok(None),
        _ => {
            if !p.parse(cstr(text_bytes(first).as_bytes()), name, context)? {
                return Ok(None);
            }
        }
    }
    for (i, arg) in args.iter().enumerate().skip(1) {
        if matches!(arg, Value::Null)
            || !p.modifier(cstr(text_bytes(arg).as_bytes()), i, name, context)?
        {
            return Ok(None);
        }
    }
    p.compute_jd();
    if p.is_error || !(0..=MAX_JD).contains(&p.jd) {
        return Ok(None);
    }
    if args.len() == 1 && p.valid_ymd && p.d > 28 {
        p.valid_ymd = false;
    }
    Ok(Some(p))
}

pub(crate) fn call(name: &str, args: &[Value], context: &dyn FunctionContext) -> Result<Value> {
    if name == "timediff" {
        return timediff(args, context);
    }
    if name == "strftime" {
        let Some(fmt) = args.first().filter(|v| !matches!(v, Value::Null)) else {
            return Ok(Value::Null);
        };
        let Some(mut x) = is_date(&args[1..], name, context)? else {
            return Ok(Value::Null);
        };
        x.compute_jd();
        x.compute_ymd_hms();
        return strftime(cstr(text_bytes(fmt).as_bytes()), x, context.max_length());
    }
    let Some(mut x) = is_date(args, name, context)? else {
        return Ok(Value::Null);
    };
    // sqlite3.c:25170–25356: each function computes only the fields it needs.
    Ok(match name {
        "julianday" => {
            x.compute_jd();
            Value::real(x.jd as f64 / 86400000.0)
        }
        "unixepoch" => {
            x.compute_jd();
            if x.use_subsec {
                Value::real(x.jd.wrapping_sub(UNIX_EPOCH_MS) as f64 / 1000.0)
            } else {
                Value::Integer(x.jd / 1000 - UNIX_EPOCH_MS / 1000)
            }
        }
        "date" | "current_date" => {
            x.compute_ymd();
            Value::text(&x.date_text())
        }
        "time" | "current_time" => {
            x.compute_hms();
            Value::text(&x.time_text())
        }
        _ => {
            x.compute_ymd_hms();
            Value::text(&format!("{} {}", x.date_text(), x.time_text()))
        }
    })
}

// strftimeFunc, sqlite3.c:25388–25500. Work in bytes, including invalid UTF-8.
fn strftime(fmt: &[u8], x: DateTime, limit: usize) -> Result<Value> {
    let mut out = Vec::new();
    let mut pos = 0;
    let mut overflow = false;
    while let Some(&c) = fmt.get(pos) {
        pos += 1;
        let text = if c != b'%' {
            vec![c]
        } else {
            let Some(&cf) = fmt.get(pos) else {
                return Ok(Value::Null);
            };
            pos += 1;
            let s = match cf {
                b'd' => format!("{:02}", x.d),
                b'e' => format!("{:2}", x.d),
                b'f' => format!("{:0>6}", format_float(x.s.min(59.999), b'f', 3, false)),
                b'F' => format!("{:04}-{:02}-{:02}", x.y, x.month, x.d),
                b'H' => format!("{:02}", x.h),
                b'k' => format!("{:2}", x.h),
                b'I' | b'l' => {
                    let mut h = x.h;
                    if h > 12 {
                        h -= 12;
                    }
                    if h == 0 {
                        h = 12;
                    }
                    if cf == b'I' {
                        format!("{h:02}")
                    } else {
                        format!("{h:2}")
                    }
                }
                b'W' | b'j' => {
                    let mut y = x;
                    y.valid_jd = false;
                    y.month = 1;
                    y.d = 1;
                    y.compute_jd();
                    let n = (x.jd - y.jd + 43200000) / DAY_MS;
                    if cf == b'W' {
                        format!("{:02}", (n + 7 - ((x.jd + 43200000) / DAY_MS) % 7) / 7)
                    } else {
                        format!("{:03}", n + 1)
                    }
                }
                b'J' => format_float(x.jd as f64 / 86400000.0, b'g', 16, false),
                b'm' => format!("{:02}", x.month),
                b'M' => format!("{:02}", x.m),
                b'p' | b'P' => {
                    let s = if x.h >= 12 { "PM" } else { "AM" };
                    if cf == b'P' {
                        s.to_ascii_lowercase()
                    } else {
                        s.to_string()
                    }
                }
                b'R' => format!("{:02}:{:02}", x.h, x.m),
                b's' => {
                    if x.use_subsec {
                        format_float(
                            x.jd.wrapping_sub(UNIX_EPOCH_MS) as f64 / 1000.0,
                            b'f',
                            3,
                            false,
                        )
                    } else {
                        (x.jd / 1000 - UNIX_EPOCH_MS / 1000).to_string()
                    }
                }
                b'S' => format!("{:02}", c_cast_f64_to_i32(x.s)),
                b'T' => format!("{:02}:{:02}:{:02}", x.h, x.m, c_cast_f64_to_i32(x.s)),
                b'u' | b'w' => {
                    let mut day = ((x.jd + 129600000) / DAY_MS) % 7;
                    if day == 0 && cf == b'u' {
                        day = 7;
                    }
                    day.to_string()
                }
                b'Y' => format!("{:04}", x.y),
                b'%' => "%".to_string(),
                _ => return Ok(Value::Null),
            };
            s.into_bytes()
        };
        // StrAccum reserves a NUL byte (sqlite3.c:31766-31772). Small O2
        // limits also depend on allocation rounding; Mica's only real limit
        // is the fixed default 1,000,000,000, a multiple of eight.
        if text.len() >= limit.saturating_sub(out.len()) {
            overflow = true;
        }
        if !overflow {
            out.extend_from_slice(&text);
        }
    }
    if overflow {
        Err(too_big())
    } else {
        Ok(Value::Text(out.into()))
    }
}

// timediffFunc, sqlite3.c:25558–25638. The two directions use different month
// adjustments; negating the forward difference is not equivalent.
fn timediff(args: &[Value], context: &dyn FunctionContext) -> Result<Value> {
    let Some(first) = args.first() else {
        return Ok(Value::Null);
    };
    let Some(second) = args.get(1) else {
        return Ok(Value::Null);
    };
    let Some(mut d1) = is_date(std::slice::from_ref(first), "timediff", context)? else {
        return Ok(Value::Null);
    };
    let Some(mut d2) = is_date(std::slice::from_ref(second), "timediff", context)? else {
        return Ok(Value::Null);
    };
    d1.compute_ymd_hms();
    d2.compute_ymd_hms();
    let forward = d1.jd >= d2.jd;
    let sign = if forward { '+' } else { '-' };
    let mut y = if forward { d1.y - d2.y } else { d2.y - d1.y };
    if y != 0 {
        d2.y = d1.y;
        d2.valid_jd = false;
        d2.compute_jd();
    }
    let mut m = if forward {
        d1.month - d2.month
    } else {
        d2.month - d1.month
    };
    if m < 0 {
        y -= 1;
        m += 12;
    }
    if m != 0 {
        d2.month = d1.month;
        d2.valid_jd = false;
        d2.compute_jd();
    }
    while if forward {
        d1.jd < d2.jd
    } else {
        d1.jd > d2.jd
    } {
        m -= 1;
        if m < 0 {
            m = 11;
            y -= 1;
        }
        if forward {
            d2.month -= 1;
            if d2.month < 1 {
                d2.month = 12;
                d2.y -= 1;
            }
        } else {
            d2.month += 1;
            if d2.month > 12 {
                d2.month = 1;
                d2.y += 1;
            }
        }
        d2.valid_jd = false;
        d2.compute_jd();
    }
    d1.jd = if forward {
        d1.jd - d2.jd
    } else {
        d2.jd - d1.jd
    };
    d1.jd += 148699540800000;
    d1.clear_ymd_hms_tz();
    d1.compute_ymd_hms();
    Ok(Value::text(&format!(
        "{sign}{y:04}-{m:02}-{:02} {:02}:{:02}:{:0>6}",
        d1.d - 1,
        d1.h,
        d1.m,
        format_float(d1.s, b'f', 3, false)
    )))
}
