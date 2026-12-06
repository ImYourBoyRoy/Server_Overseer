//! Civil (wall-clock) date and time types with strict string forms, and the calendar arithmetic around them. No time
//! zone, no clock, no library: Howard Hinnant's days-from-civil algorithms, valid for years 2000 to 2099 only.

use super::consts::{YEAR_MAX, YEAR_MIN};
use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Year, month and day of a day count since 1970-01-01 for any day count a signed 64-bit second count can reach, not only
/// 2000 to 2099. For display only (a run that starts near the end of 2099 can finish in 2100); the calendar types above
/// never hold such a date.
pub fn display_date_from_days(days: i64) -> (i64, u8, u8) {
    let (y, m, d) = civil_from_days(days);
    (y, m as u8, d as u8)
}

fn two_digits(s: &[u8]) -> Option<u8> {
    match s {
        [a @ b'0'..=b'9', b @ b'0'..=b'9'] => Some((a - b'0') * 10 + (b - b'0')),
        _ => None,
    }
}

/// A Monday-first weekday. JSON: `"mon"` to `"sun"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Weekday {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl Weekday {
    pub const ALL: [Weekday; 7] = [Weekday::Mon, Weekday::Tue, Weekday::Wed, Weekday::Thu, Weekday::Fri, Weekday::Sat, Weekday::Sun];

    /// Monday is 0.
    pub fn index(self) -> u8 {
        self as u8
    }

    pub fn from_index(i: i64) -> Weekday {
        Self::ALL[i.rem_euclid(7) as usize]
    }

    pub fn full_name(self) -> &'static str {
        match self {
            Weekday::Mon => "Monday",
            Weekday::Tue => "Tuesday",
            Weekday::Wed => "Wednesday",
            Weekday::Thu => "Thursday",
            Weekday::Fri => "Friday",
            Weekday::Sat => "Saturday",
            Weekday::Sun => "Sunday",
        }
    }

    pub fn short_name(self) -> &'static str {
        match self {
            Weekday::Mon => "Mon",
            Weekday::Tue => "Tue",
            Weekday::Wed => "Wed",
            Weekday::Thu => "Thu",
            Weekday::Fri => "Fri",
            Weekday::Sat => "Sat",
            Weekday::Sun => "Sun",
        }
    }
}

/// A calendar-valid date in 2000 to 2099. JSON: `"YYYY-MM-DD"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Date {
    year: i16,
    month: u8,
    day: u8,
}

pub const MONTH_NAMES: [&str; 12] =
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

impl Date {
    pub fn new(year: i16, month: u8, day: u8) -> Result<Date, String> {
        if !(YEAR_MIN..=YEAR_MAX).contains(&year) {
            return Err(format!("the year must be {YEAR_MIN} to {YEAR_MAX}"));
        }
        if !(1..=12).contains(&month) {
            return Err(format!("{month} is not a month"));
        }
        if day == 0 || day > Self::days_in_month(year, month) {
            return Err(format!("{year:04}-{month:02}-{day:02} is not a date on the calendar"));
        }
        Ok(Date { year, month, day })
    }

    /// Strictly `YYYY-MM-DD`: ten ASCII characters, nothing else.
    pub fn parse(s: &str) -> Result<Date, String> {
        let b = s.as_bytes();
        if b.len() == 10 && b[4] == b'-' && b[7] == b'-' {
            let year = two_digits(&b[0..2]).zip(two_digits(&b[2..4])).map(|(h, l)| h as i16 * 100 + l as i16);
            if let (Some(y), Some(m), Some(d)) = (year, two_digits(&b[5..7]), two_digits(&b[8..10])) {
                return Date::new(y, m, d);
            }
        }
        Err(format!("{s:?} is not a date written YYYY-MM-DD"))
    }

    pub fn year(self) -> i16 {
        self.year
    }
    pub fn month(self) -> u8 {
        self.month
    }
    pub fn day(self) -> u8 {
        self.day
    }

    pub fn is_leap(year: i16) -> bool {
        (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
    }

    pub fn days_in_month(year: i16, month: u8) -> u8 {
        match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            _ if Self::is_leap(year) => 29,
            _ => 28,
        }
    }

    pub fn days_since_epoch(self) -> i64 {
        days_from_civil(self.year as i64, self.month as i64, self.day as i64)
    }

    /// `None` outside 2000 to 2099.
    pub fn from_days(days: i64) -> Option<Date> {
        let (y, m, d) = civil_from_days(days);
        if (YEAR_MIN as i64..=YEAR_MAX as i64).contains(&y) { Some(Date { year: y as i16, month: m as u8, day: d as u8 }) } else { None }
    }

    pub fn add_days(self, n: i64) -> Option<Date> {
        Date::from_days(self.days_since_epoch().checked_add(n)?)
    }

    pub fn weekday(self) -> Weekday {
        Weekday::from_index(self.days_since_epoch() + 3)
    }

    pub fn last_of_month(self) -> Date {
        Date { day: Self::days_in_month(self.year, self.month), ..self }
    }

    pub fn first_of_month(self) -> Date {
        Date { day: 1, ..self }
    }

    /// The first day of the next month, or `None` after December 2099.
    pub fn next_month(self) -> Option<Date> {
        self.last_of_month().add_days(1)
    }

    /// `1 January 2027`.
    pub fn long_text(self) -> String {
        format!("{} {} {}", self.day, MONTH_NAMES[self.month as usize - 1], self.year)
    }
}

impl fmt::Display for Date {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

impl Serialize for Date {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Date {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Date::parse(&s).map_err(de::Error::custom)
    }
}

/// A time of day to the minute, 00:00 to 23:59. JSON: `"HH:MM"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimeOfDay(u16);

impl TimeOfDay {
    pub fn new(hour: u8, minute: u8) -> Result<TimeOfDay, String> {
        if hour > 23 || minute > 59 {
            return Err(format!("{hour:02}:{minute:02} is not a time of day"));
        }
        Ok(TimeOfDay(hour as u16 * 60 + minute as u16))
    }

    pub fn from_minutes(minutes: u16) -> Option<TimeOfDay> {
        (minutes < 1440).then_some(TimeOfDay(minutes))
    }

    pub fn parse(s: &str) -> Result<TimeOfDay, String> {
        let b = s.as_bytes();
        match (b.len() == 5 && b[2] == b':', b.get(0..2).and_then(two_digits), b.get(3..5).and_then(two_digits)) {
            (true, Some(h), Some(m)) => TimeOfDay::new(h, m),
            _ => Err(format!("{s:?} is not a time written HH:MM (00:00 to 23:59)")),
        }
    }

    pub fn minutes(self) -> u16 {
        self.0
    }
    pub fn hour(self) -> u8 {
        (self.0 / 60) as u8
    }
    pub fn minute(self) -> u8 {
        (self.0 % 60) as u8
    }
}

impl fmt::Display for TimeOfDay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}:{:02}", self.hour(), self.minute())
    }
}

impl Serialize for TimeOfDay {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for TimeOfDay {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        TimeOfDay::parse(&s).map_err(de::Error::custom)
    }
}

/// A wall-clock date and time without a zone. JSON: `"YYYY-MM-DDTHH:MM"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalDateTime {
    pub date: Date,
    pub time: TimeOfDay,
}

impl LocalDateTime {
    pub fn parse(s: &str) -> Result<LocalDateTime, String> {
        let bad = || format!("{s:?} is not a date and time written YYYY-MM-DDTHH:MM");
        if s.len() != 16 || s.as_bytes()[10] != b'T' {
            return Err(bad());
        }
        let date = Date::parse(&s[..10]).map_err(|_| bad())?;
        let time = TimeOfDay::parse(&s[11..]).map_err(|_| bad())?;
        Ok(LocalDateTime { date, time })
    }
}

impl fmt::Display for LocalDateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}T{}", self.date, self.time)
    }
}

impl Serialize for LocalDateTime {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for LocalDateTime {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        LocalDateTime::parse(&s).map_err(de::Error::custom)
    }
}

/// A day of the month in a monthly rule: a number (range checked by validation) or the last day. JSON: an integer or `"last"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DayOfMonth {
    Day(u8),
    Last,
}

/// Which weekday of the month: a number (range checked by validation) or the last. JSON: an integer or `"last"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Nth {
    N(u8),
    Last,
}

struct NumOrLast(&'static str);

impl Visitor<'_> for NumOrLast {
    type Value = Option<u8>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a whole number or the word \"last\" ({})", self.0)
    }
    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
        u8::try_from(v).map(Some).map_err(|_| E::custom(format!("{v} is out of range for {}", self.0)))
    }
    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
        u8::try_from(v).map(Some).map_err(|_| E::custom(format!("{v} is out of range for {}", self.0)))
    }
    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
        if v == "last" { Ok(None) } else { Err(E::invalid_value(de::Unexpected::Str(v), &self)) }
    }
}

impl Serialize for DayOfMonth {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            DayOfMonth::Day(n) => s.serialize_u8(*n),
            DayOfMonth::Last => s.serialize_str("last"),
        }
    }
}

impl<'de> Deserialize<'de> for DayOfMonth {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match d.deserialize_any(NumOrLast("a day of the month"))? {
            Some(n) => DayOfMonth::Day(n),
            None => DayOfMonth::Last,
        })
    }
}

impl Serialize for Nth {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Nth::N(n) => s.serialize_u8(*n),
            Nth::Last => s.serialize_str("last"),
        }
    }
}

impl<'de> Deserialize<'de> for Nth {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match d.deserialize_any(NumOrLast("which weekday of the month"))? {
            Some(n) => Nth::N(n),
            None => Nth::Last,
        })
    }
}

/// English ordinal: 1st, 2nd, 3rd, 4th, 11th, 21st.
pub fn ordinal(n: u32) -> String {
    let suffix = match (n % 100, n % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_round_trip_for_a_century() {
        let mut d = Date::new(2000, 1, 1).unwrap();
        assert_eq!(d.days_since_epoch(), 10_957);
        for days in (10_957..).take(36_525) {
            assert_eq!(Date::from_days(days), Some(d));
            assert_eq!(Date::parse(&d.to_string()), Ok(d));
            match d.add_days(1) {
                Some(n) => d = n,
                None => break,
            }
        }
        assert_eq!(d, Date::new(2099, 12, 31).unwrap());
        assert!(Date::from_days(d.days_since_epoch() + 1).is_none());
        assert!(Date::from_days(Date::new(2000, 1, 1).unwrap().days_since_epoch() - 1).is_none());
    }

    #[test]
    fn display_dates_continue_past_the_calendar_types_range() {
        assert_eq!(display_date_from_days(Date::new(2099, 12, 31).unwrap().days_since_epoch() + 1), (2100, 1, 1));
        assert_eq!(display_date_from_days(Date::new(2000, 1, 1).unwrap().days_since_epoch() - 1), (1999, 12, 31));
        assert_eq!(display_date_from_days(Date::new(2026, 12, 4).unwrap().days_since_epoch()), (2026, 12, 4));
        // 2100 is not a leap year, so the day after 2100-02-28 is 2100-03-01.
        assert_eq!(display_date_from_days(Date::new(2099, 12, 31).unwrap().days_since_epoch() + 31 + 28 + 1), (2100, 3, 1));
        let _ = display_date_from_days(i64::MAX / 86_400);
        let _ = display_date_from_days(i64::MIN / 86_400);
    }

    #[test]
    fn weekday_matches_known_days() {
        assert_eq!(Date::new(2026, 12, 4).unwrap().weekday(), Weekday::Fri);
        assert_eq!(Date::new(2026, 3, 8).unwrap().weekday(), Weekday::Sun);
        assert_eq!(Date::new(2000, 1, 1).unwrap().weekday(), Weekday::Sat);
        assert_eq!(Date::new(2028, 2, 29).unwrap().weekday(), Weekday::Tue);
    }

    #[test]
    fn strict_forms_refuse_everything_else() {
        for bad in [
            "2026-1-01",
            "2026-13-01",
            "2026-02-29",
            "2026/12/01",
            " 2026-12-01",
            "2026-12-01 ",
            "1999-12-31",
            "2100-01-01",
            "２０２６-12-01",
            "",
        ] {
            assert!(Date::parse(bad).is_err(), "{bad:?}");
        }
        assert!(Date::parse("2028-02-29").is_ok());
        for bad in ["3:30", "03:3", "24:00", "03:60", "+3:30", "03-30", "03:30 ", "0３:30"] {
            assert!(TimeOfDay::parse(bad).is_err(), "{bad:?}");
        }
        assert_eq!(TimeOfDay::parse("23:59").unwrap().minutes(), 1439);
        assert!(LocalDateTime::parse("2026-03-07T22:00").is_ok());
        for bad in ["2026-03-07 22:00", "2026-03-07T22:00:00", "2026-03-07T2:00", "2026-03-07"] {
            assert!(LocalDateTime::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn day_of_month_is_a_number_or_last() {
        assert_eq!(serde_json::from_str::<DayOfMonth>("15").unwrap(), DayOfMonth::Day(15));
        assert_eq!(serde_json::from_str::<DayOfMonth>("\"last\"").unwrap(), DayOfMonth::Last);
        assert!(serde_json::from_str::<DayOfMonth>("\"first\"").is_err());
        assert!(serde_json::from_str::<DayOfMonth>("300").is_err());
        assert!(serde_json::from_str::<DayOfMonth>("-1").is_err());
        assert!(serde_json::from_str::<DayOfMonth>("1.5").is_err());
        assert_eq!(serde_json::to_string(&vec![DayOfMonth::Day(1), DayOfMonth::Last]).unwrap(), "[1,\"last\"]");
        assert_eq!(serde_json::from_str::<Nth>("\"last\"").unwrap(), Nth::Last);
        assert!(DayOfMonth::Day(28) < DayOfMonth::Last);
    }

    #[test]
    fn ordinals() {
        let got: Vec<String> = [1, 2, 3, 4, 11, 12, 13, 21, 22, 23, 24, 28].iter().map(|n| ordinal(*n)).collect();
        assert_eq!(got, ["1st", "2nd", "3rd", "4th", "11th", "12th", "13th", "21st", "22nd", "23rd", "24th", "28th"]);
    }
}
