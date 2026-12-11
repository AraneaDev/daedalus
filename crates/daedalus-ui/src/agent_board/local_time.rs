//! The local time zone's offset from UTC, so the conversation shows times the person
//! reads on their own clock. Daylight saving applies per moment, so the offset is asked
//! for the time being shown.

/// Minutes east of UTC in the local time zone at `at_ms`; 0 when the zone is unknown.
pub(super) fn utc_offset_minutes(at_ms: u64) -> i32 {
    let seconds = (at_ms / 1000) as i64;
    platform::offset_seconds(seconds).map_or(0, |offset| (offset / 60) as i32)
}

#[cfg(unix)]
mod platform {
    use nix::libc;

    pub(super) fn offset_seconds(seconds: i64) -> Option<i64> {
        let time = libc::time_t::try_from(seconds).ok()?;
        // SAFETY: `tm` is plain integers, and a null pointer field is never read here.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        // SAFETY: `localtime_r` writes only into the `tm` it is given and reads only
        // `time`; both live on this stack frame for the whole call.
        let converted = unsafe { libc::localtime_r(&time, &mut tm) };
        // `c_long` is narrower than `i64` on 32-bit targets.
        #[allow(clippy::useless_conversion)]
        let offset = i64::from(tm.tm_gmtoff);
        (!converted.is_null()).then_some(offset)
    }
}

#[cfg(windows)]
mod platform {
    /// The C runtime's broken-down time.
    #[repr(C)]
    #[derive(Default)]
    struct Tm {
        tm_sec: i32,
        tm_min: i32,
        tm_hour: i32,
        tm_mday: i32,
        tm_mon: i32,
        tm_year: i32,
        tm_wday: i32,
        tm_yday: i32,
        tm_isdst: i32,
    }

    unsafe extern "C" {
        fn _localtime64_s(tm: *mut Tm, time: *const i64) -> i32;
        fn _mkgmtime64(tm: *mut Tm) -> i64;
    }

    pub(super) fn offset_seconds(seconds: i64) -> Option<i64> {
        let mut tm = Tm::default();
        // SAFETY: both calls read and write only the `Tm` and the time on this stack
        // frame, which outlive them.
        let failed = unsafe { _localtime64_s(&mut tm, &seconds) } != 0;
        if failed {
            return None;
        }
        // The local wall-clock time read as if it were UTC, less the moment itself.
        // SAFETY: `_mkgmtime64` reads and normalises only the `Tm` on this stack frame.
        let local = unsafe { _mkgmtime64(&mut tm) };
        (local != -1).then_some(local - seconds)
    }
}

#[cfg(not(any(unix, windows)))]
mod platform {
    pub(super) fn offset_seconds(_seconds: i64) -> Option<i64> {
        None
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_offset_is_whole_minutes_within_a_day() {
        let offset = super::utc_offset_minutes(1_765_053_060_000);
        assert!(offset.abs() < 24 * 60, "{offset}");
    }
}
