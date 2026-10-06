//! Host clock conversion, SQLite unixCurrentTimeInt64 (sqlite3.c:44858–44879).
use mica_types::{Error, Result, ResultCode};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) fn current_time() -> Result<i64> {
    julian_milliseconds(SystemTime::now())
}

fn julian_milliseconds(time: SystemTime) -> Result<i64> {
    // gettimeofday normalizes pre-epoch timeval values. Flooring, rather than
    // truncating toward zero, reproduces sec*1000 + usec/1000 for those values.
    let ms = match time.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_millis() as i128,
        Err(e) => -(e.duration().as_nanos().div_ceil(1_000_000) as i128),
    };
    i64::try_from(210_866_760_000_000_i128 + ms)
        .map_err(|_| Error::new(ResultCode::Error, "current time unavailable"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn host_clock_floors_on_both_sides_of_epoch() {
        for (time, expected) in [
            (UNIX_EPOCH, 210_866_760_000_000),
            (UNIX_EPOCH - Duration::from_micros(1), 210_866_759_999_999),
            (
                UNIX_EPOCH - Duration::from_millis(1001),
                210_866_759_998_999,
            ),
            (
                UNIX_EPOCH + Duration::from_micros(1999),
                210_866_760_000_001,
            ),
        ] {
            assert_eq!(julian_milliseconds(time).unwrap(), expected);
        }
    }
}
