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
    fn a_timestamp_out_of_range_does_not_panic() {
        assert!(format_timestamp_in(u64::MAX, TimeZone::UTC).starts_with("9999-"));
    }
}
