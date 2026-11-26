// SPDX-License-Identifier: MIT OR Apache-2.0

#[path = "../kernel/src/calendar.rs"]
mod calendar;

use calendar::DateTime;

fn date(year: u16, month: u8, day: u8) -> DateTime {
    DateTime { year, month, day, hour: 23, minute: 59, second: 59 }
}

#[test]
fn formats_gregorian_dates() {
    assert_eq!(&date(2024, 2, 29).format_utc().unwrap(), b"2024-02-29T23:59:59Z");
    assert_eq!(&date(2000, 2, 29).format_utc().unwrap(), b"2000-02-29T23:59:59Z");
}

#[test]
fn rejects_invalid_dates_and_times() {
    for value in [date(1900, 2, 29), date(2023, 2, 29), date(2024, 4, 31), date(0, 1, 1), date(10000, 1, 1), date(2024, 0, 1), date(2024, 1, 0), DateTime { hour: 24, ..date(2024, 1, 1) }, DateTime { minute: 60, ..date(2024, 1, 1) }, DateTime { second: 60, ..date(2024, 1, 1) }] {
        assert!(value.format_utc().is_err(), "{value:?}");
    }
}
