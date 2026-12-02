// SPDX-License-Identifier: MIT OR Apache-2.0

//! Validated Gregorian UTC calendar values; clock sources are platform-specific.

/// A Gregorian date and time in UTC, with no leap-second representation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateTime {
    /// Gregorian year, from 1 through 9999.
    pub year: u16,
    /// Month, from 1 through 12.
    pub month: u8,
    /// Day of the month, starting at 1.
    pub day: u8,
    /// Hour in UTC, from 0 through 23.
    pub hour: u8,
    /// Minute, from 0 through 59.
    pub minute: u8,
    /// Second, from 0 through 59.
    pub second: u8,
}

impl DateTime {
    /// Validate a calendar value, returning an error for impossible dates or times.
    pub fn validate(self) -> Result<Self, &'static str> {
        let leap = self.year % 4 == 0 && (self.year % 100 != 0 || self.year % 400 == 0);
        let days = match self.month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if leap => 29,
            2 => 28,
            _ => return Err("Invalid calendar month"),
        };
        if self.year == 0
            || self.year > 9999
            || self.day == 0
            || self.day > days
            || self.hour > 23
            || self.minute > 59
            || self.second > 59
        {
            return Err("Invalid calendar date or time");
        }
        Ok(self)
    }

    /// Format a validated value as `YYYY-MM-DDTHH:MM:SSZ`.
    pub fn format_utc(self) -> Result<[u8; 20], &'static str> {
        let value = self.validate()?;
        let mut out = *b"0000-00-00T00:00:00Z";
        let year = value.year;
        out[0] += (year / 1000) as u8;
        out[1] += ((year / 100) % 10) as u8;
        out[2] += ((year / 10) % 10) as u8;
        out[3] += (year % 10) as u8;
        for (index, number) in [
            (5, value.month),
            (8, value.day),
            (11, value.hour),
            (14, value.minute),
            (17, value.second),
        ] {
            out[index] += number / 10;
            out[index + 1] += number % 10;
        }
        Ok(out)
    }
}
