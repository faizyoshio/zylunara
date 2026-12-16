//! Clock/date formatting from broken-down time values.
//!
//! Core never reads the system clock itself (that is the platform
//! layer's job); it only formats the values it is handed, which keeps
//! this testable with fixed inputs.

use crate::i18n::Locale;

/// Broken-down local time, as reported by the OS.
/// `weekday` follows the Win32 convention: 0 = Sunday .. 6 = Saturday.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BrokenDownTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub weekday: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

const WEEKDAYS_ID: [&str; 7] = ["Min", "Sen", "Sel", "Rab", "Kam", "Jum", "Sab"];
const WEEKDAYS_EN: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS_ID: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "Mei", "Jun", "Jul", "Agu", "Sep", "Okt", "Nov", "Des",
];
const MONTHS_EN: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Format for the top bar clock.
///
/// Indonesian: `Rab, 16 Des 2026  22.36` (24-hour, dot separator — the
/// common Indonesian convention). English: `Wed, Dec 16, 2026  10:36 PM`.
/// Out-of-range fields are clamped rather than panicking, because the
/// values cross an FFI boundary.
pub fn format_clock(locale: Locale, time: &BrokenDownTime) -> String {
    let weekday = (time.weekday % 7) as usize;
    let month = time.month.clamp(1, 12) as usize - 1;
    let day = time.day.clamp(1, 31);
    let hour = time.hour % 24;
    let minute = time.minute % 60;
    match locale {
        Locale::Id => format!(
            "{}, {} {} {}  {:02}.{:02}",
            WEEKDAYS_ID[weekday], day, MONTHS_ID[month], time.year, hour, minute
        ),
        Locale::En => {
            let (hour12, suffix) = match hour {
                0 => (12, "AM"),
                1..=11 => (hour, "AM"),
                12 => (12, "PM"),
                h => (h - 12, "PM"),
            };
            format!(
                "{}, {} {}, {}  {}:{:02} {}",
                WEEKDAYS_EN[weekday], MONTHS_EN[month], day, time.year, hour12, minute, suffix
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> BrokenDownTime {
        // Wednesday 16 Dec 2026, 22:36.
        BrokenDownTime {
            year: 2026,
            month: 12,
            day: 16,
            weekday: 3,
            hour: 22,
            minute: 36,
            second: 0,
        }
    }

    #[test]
    fn indonesian_format() {
        assert_eq!(
            format_clock(Locale::Id, &sample()),
            "Rab, 16 Des 2026  22.36"
        );
    }

    #[test]
    fn english_format() {
        assert_eq!(
            format_clock(Locale::En, &sample()),
            "Wed, Dec 16, 2026  10:36 PM"
        );
    }

    #[test]
    fn midnight_and_noon_english() {
        let mut t = sample();
        t.hour = 0;
        t.minute = 5;
        assert!(format_clock(Locale::En, &t).ends_with("12:05 AM"));
        assert!(format_clock(Locale::Id, &t).ends_with("00.05"));
        t.hour = 12;
        assert!(format_clock(Locale::En, &t).ends_with("12:05 PM"));
    }

    #[test]
    fn out_of_range_fields_do_not_panic() {
        let t = BrokenDownTime {
            year: 2026,
            month: 99,
            day: 0,
            weekday: 42,
            hour: 25,
            minute: 61,
            second: 0,
        };
        assert_eq!(format_clock(Locale::Id, &t), "Min, 1 Des 2026  01.01");
    }
}
