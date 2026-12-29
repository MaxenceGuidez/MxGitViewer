use jiff::{Timestamp, ZonedDateTime, civil::Date, tz::TimeZone};
use std::sync::LazyLock;

static ZONE: LazyLock<TimeZone> = LazyLock::new(TimeZone::system);

fn local(seconds: i64) -> ZonedDateTime {
    Timestamp::from_second(seconds).unwrap_or(Timestamp::UNIX_EPOCH).to_zoned_datetime(ZONE.clone())
}

pub fn today() -> Date {
    Timestamp::now().to_zoned_datetime(ZONE.clone()).date()
}

/// `Today 12:29`, `Yesterday 08:10` or `27/12/2026 08:10`.
pub fn short(seconds: i64, today: Date) -> String {
    let time: ZonedDateTime = local(seconds);
    let (hour, minute) = (time.hour(), time.minute());
    let date: Date = time.date();
    if date == today {
        format!("Today {hour:02}:{minute:02}")
    } else if today.yesterday().is_ok_and(|yesterday| yesterday == date) {
        format!("Yesterday {hour:02}:{minute:02}")
    } else {
        full(seconds, " ")
    }
}

pub fn date(seconds: i64) -> String {
    let time: ZonedDateTime = local(seconds);
    format!("{:02}/{:02}/{}", time.day(), time.month(), time.year())
}

pub fn full(seconds: i64, separator: &str) -> String {
    let time: ZonedDateTime = local(seconds);
    format!("{}{separator}{:02}:{:02}", date(seconds), time.hour(), time.minute())
}
