use jiff::{Timestamp, ZonedDateTime, civil::Date, tz::TimeZone};
use mx_git_viewer::language::tr;
use mx_git_viewer::text;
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
        text!("Today {hour}:{minute}", hour = format!("{hour:02}"), minute = format!("{minute:02}"))
    } else if today.yesterday().is_ok_and(|yesterday| yesterday == date) {
        text!("Yesterday {hour}:{minute}", hour = format!("{hour:02}"), minute = format!("{minute:02}"))
    } else {
        full(seconds, " ")
    }
}

/// `Today`, `Yesterday` or `27/12/2026`.
pub fn day(date: Date, today: Date) -> String {
    match today.yesterday() {
        _ if date == today => tr("Today").into(),
        Ok(yesterday) if yesterday == date => tr("Yesterday").into(),
        _ => format!("{:02}/{:02}/{}", date.day(), date.month(), date.year()),
    }
}

pub fn date(seconds: i64) -> String {
    let time: ZonedDateTime = local(seconds);
    format!("{:02}/{:02}/{}", time.day(), time.month(), time.year())
}

/// `27/12/2026 at 08:10`
pub fn at(seconds: i64) -> String {
    let time: ZonedDateTime = local(seconds);
    text!("{date} at {time}", date = date(seconds), time = format!("{:02}:{:02}", time.hour(), time.minute()))
}

pub fn full(seconds: i64, separator: &str) -> String {
    let time: ZonedDateTime = local(seconds);
    format!("{}{separator}{:02}:{:02}", date(seconds), time.hour(), time.minute())
}
