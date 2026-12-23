//! Date/time shown to the user: checkpoint and authorship lists (`* @`,
//! `* h`, `@ -`). The history itself only stores seconds since the
//! Unix epoch; the time zone is a display concern.

use jiff::Timestamp;
use jiff::tz::TimeZone;

/// `secs` (since the Unix epoch) as `YYYY-MM-DD HH:MM:SS` in the
/// system's time zone — UTC if it can't be determined.
pub fn format_timestamp(secs: u64) -> String {
    format_timestamp_in(secs, TimeZone::system())
}

/// `secs` as short as a list column allows, next to `now`: `HH:MM` on
/// the same day, `MM-DD` in the same year, `YYYY-MM-DD` before that.
pub fn format_short_timestamp(secs: u64, now: u64) -> String {
    short_timestamp_in(secs, now, TimeZone::system())
}

/// The time of day of `secs`, `HH:MM`, in the system's time zone.
pub fn format_clock(secs: u64) -> String {
    clock_in(secs, TimeZone::system())
}

fn clock_in(secs: u64, zone: TimeZone) -> String {
    // The same moment as "now": always the short form's same day.
    short_timestamp_in(secs, secs, zone)
}

fn short_timestamp_in(secs: u64, now: u64, zone: TimeZone) -> String {
    let zoned = |secs: u64| {
        i64::try_from(secs)
            .ok()
            .and_then(|secs| Timestamp::from_second(secs).ok())
            .unwrap_or(Timestamp::MAX)
            .to_zoned_datetime(zone.clone())
    };
    let (then, today) = (zoned(secs), zoned(now));
    let format = if then.date() == today.date() {
        "%H:%M"
    } else if then.year() == today.year() {
        "%m-%d"
    } else {
        "%Y-%m-%d"
    };
    then.strftime(format).to_string()
}

fn format_timestamp_in(secs: u64, zone: TimeZone) -> String {
    i64::try_from(secs)
        .ok()
        .and_then(|secs| Timestamp::from_second(secs).ok())
        .unwrap_or(Timestamp::MAX)
        .to_zoned_datetime(zone)
        .strftime("%Y-%m-%d %H:%M:%S")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_dates_in_utc() {
        // Checked with `date -u -d @<seconds>`.
        let utc = |secs| format_timestamp_in(secs, TimeZone::UTC);
        assert_eq!(utc(0), "1970-01-01 00:00:00");
        assert_eq!(utc(1_609_459_200), "2021-01-01 00:00:00");
        assert_eq!(utc(1_732_000_000), "2024-11-19 07:06:40");
    }

    /// A checkpoint made at 21:18 in São Paulo (UTC-3) was listed at
    /// 00:18 of the next day.
    #[test]
    fn the_zone_moves_the_hour_and_the_day() {
        let sao_paulo = TimeZone::fixed(jiff::tz::offset(-3));
        assert_eq!(
            format_timestamp_in(1_797_293_923, sao_paulo),
            "2026-12-14 21:18:43"
        );
    }

    #[test]
    fn the_short_form_drops_what_today_already_says() {
        let utc = |secs, now| short_timestamp_in(secs, now, TimeZone::UTC);
        // 2024-11-19 07:06:40 UTC.
        let then = 1_732_000_000;
        assert_eq!(utc(then, then + 3_600), "07:06");
        assert_eq!(utc(then, then + 86_400), "11-19");
        assert_eq!(utc(then, then + 86_400 * 60), "2024-11-19");
    }

    #[test]
    fn the_clock_is_the_time_of_day() {
        assert_eq!(clock_in(1_732_000_000, TimeZone::UTC), "07:06");
    }

    #[test]
    fn a_timestamp_out_of_range_does_not_panic() {
        assert!(format_timestamp_in(u64::MAX, TimeZone::UTC).starts_with("9999-"));
    }
}
