//! Calendar days and months: the names the archives, the partitions and the
//! import row use for the same span of time.

use chrono::{Datelike, NaiveDate, Utc};

/// One calendar day: the `observed_on` of a price row and the name of a day
/// folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Day(pub NaiveDate);

/// One calendar month: the partition `sql` writes and the key of the import row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Month {
    pub year: i32,
    pub number: u32,
}

/// The years a day or a month may name: wide enough for every day TCGCSV has ever
/// published, narrow enough that no date accepted here is one whose own month
/// arithmetic cannot be finished. A partition bound, an archive name and an import
/// row are all built from these, so the bound is stated once, here.
const FIRST_YEAR: i32 = 2000;
const LAST_YEAR: i32 = 2100;

fn year_within(year: i32, text: &str, what: &str) -> Result<(), String> {
    if (FIRST_YEAR..=LAST_YEAR).contains(&year) {
        return Ok(());
    }
    Err(format!(
        "need a {what} of a year between {FIRST_YEAR} and {LAST_YEAR}, got {text:?}"
    ))
}

impl Day {
    pub fn iso(&self) -> String {
        self.0.format("%Y-%m-%d").to_string()
    }

    pub fn month(&self) -> Month {
        Month {
            year: self.0.year(),
            number: self.0.month(),
        }
    }

    /// The next day, or `None` at chrono's ceiling, which no archive reaches.
    pub fn next(&self) -> Option<Day> {
        self.0.succ_opt().map(Day)
    }

    /// The days `self` through `last` hold, both ends counted: what `span` would
    /// build. A day after `self` answers at least 1.
    pub fn days_through(&self, last: Day) -> i64 {
        i64::from(last.0.num_days_from_ce() - self.0.num_days_from_ce()) + 1
    }

    /// Every day from `self` through `last`, in order; empty when `last` is
    /// before `self`.
    pub fn span(&self, last: Day) -> Vec<Day> {
        let mut days = Vec::new();
        let mut at = *self;
        while at <= last {
            days.push(at);
            match at.next() {
                Some(next) => at = next,
                None => break,
            }
        }
        days
    }

    /// A day from its own `YYYY-MM-DD` name. Only for values the writer of the
    /// call can see are well formed, which is what makes it a test's own: a run
    /// parses the names it reads and refuses the ones that are not days.
    #[cfg(test)]
    pub fn exact(text: &str) -> Day {
        parse_day(text).expect("a YYYY-MM-DD day written in this crate")
    }
}

impl Month {
    /// The month's first day, which is what `history_month_imports.month` holds.
    pub fn first(&self) -> Day {
        Day(NaiveDate::from_ymd_opt(self.year, self.number, 1)
            .expect("a month between 1 and 12 always has a first day"))
    }

    /// The day after the month's last day: the partition's upper bound, which is
    /// January of the next year for December.
    pub fn first_of_next(&self) -> Day {
        let (year, number) = if self.number == 12 {
            (self.year + 1, 1)
        } else {
            (self.year, self.number + 1)
        };
        Day(NaiveDate::from_ymd_opt(year, number, 1)
            .expect("a month between 1 and 12 always has a next first day"))
    }

    /// The month's last day: the last day an archive of this month may be for.
    pub fn last(&self) -> Day {
        Day(self.first_of_next().0 - chrono::Duration::days(1))
    }

    /// `YYYY-MM`, as `--month` takes it and as the report writes it.
    pub fn iso(&self) -> String {
        format!("{:04}-{:02}", self.year, self.number)
    }

    pub fn holds(&self, day: Day) -> bool {
        day.month() == *self
    }
}

/// The shape `YYYY-MM-DD`: four digits, a dash, two, a dash, two. Directory
/// names go through this, so `2024-2-8` is not a day folder.
fn day_shape(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit())
}

/// `YYYY-MM`: six characters, four digits, a dash, two digits.
fn month_shape(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 7
        && bytes[4] == b'-'
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[5..].iter().all(u8::is_ascii_digit)
}

/// A `YYYY-MM-DD` day of a year between `FIRST_YEAR` and `LAST_YEAR`.
pub fn parse_day(text: &str) -> Result<Day, String> {
    if !day_shape(text) {
        return Err(format!("need a YYYY-MM-DD day, got {text:?}"));
    }
    let year = text[..4].parse::<i32>().expect("four ASCII digits");
    year_within(year, text, "day")?;
    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .map(Day)
        .map_err(|error| format!("need a real YYYY-MM-DD day, got {text:?} ({error})"))
}

/// A `YYYY-MM` month of a year between `FIRST_YEAR` and `LAST_YEAR`.
pub fn parse_month(text: &str) -> Result<Month, String> {
    if !month_shape(text) {
        return Err(format!("need a YYYY-MM month, got {text:?}"));
    }
    let year = text[..4].parse::<i32>().expect("four ASCII digits");
    year_within(year, text, "month")?;
    let number = text[5..].parse::<u32>().expect("two ASCII digits");
    if !(1..=12).contains(&number) {
        return Err(format!("need a month from 01 to 12, got {text:?}"));
    }
    Ok(Month { year, number })
}

/// The run's own start, UTC, ISO 8601: the `started_at` of the import row.
pub fn started_at() -> String {
    Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_parses_only_in_its_own_shape() {
        assert_eq!(parse_day("2024-02-08").unwrap().iso(), "2024-02-08");
        for wrong in [
            "2024-2-8",
            "2024-02-8",
            "24-02-08",
            "2024-02-08 ",
            "2024-02-08T0",
        ] {
            assert!(parse_day(wrong).is_err(), "parsed {wrong:?} as a day");
        }
        assert!(
            parse_day("2024-02-30").is_err(),
            "parsed a day that does not exist"
        );
    }

    #[test]
    fn a_leap_day_is_a_day_and_the_day_after_it_is_the_first_of_march() {
        let leap = parse_day("2024-02-29").unwrap();
        assert_eq!(leap.next().unwrap().iso(), "2024-03-01");
        assert!(parse_day("2023-02-29").is_err());
    }

    #[test]
    fn a_month_parses_only_in_its_own_shape() {
        assert_eq!(parse_month("2024-02").unwrap().iso(), "2024-02");
        assert_eq!(parse_month("2024-12").unwrap().iso(), "2024-12");
        for wrong in ["2024-2", "2024-13", "2024-00", "2024-02-01", "24-02"] {
            assert!(parse_month(wrong).is_err(), "parsed {wrong:?} as a month");
        }
    }

    #[test]
    fn december_ends_where_the_next_year_begins() {
        let december = parse_month("2024-12").unwrap();
        assert_eq!(december.first().iso(), "2024-12-01");
        assert_eq!(december.first_of_next().iso(), "2025-01-01");
        let february = parse_month("2024-02").unwrap();
        assert_eq!(february.first_of_next().iso(), "2024-03-01");
    }

    #[test]
    fn a_month_holds_its_own_days_and_no_others() {
        let month = parse_month("2024-02").unwrap();
        assert!(month.holds(parse_day("2024-02-29").unwrap()));
        assert!(!month.holds(parse_day("2024-03-01").unwrap()));
        assert!(!month.holds(parse_day("2024-01-31").unwrap()));
    }

    #[test]
    fn a_span_includes_both_ends() {
        let days = parse_day("2024-02-28")
            .unwrap()
            .span(parse_day("2024-03-02").unwrap());
        let names: Vec<String> = days.iter().map(Day::iso).collect();
        assert_eq!(
            names,
            ["2024-02-28", "2024-02-29", "2024-03-01", "2024-03-02"]
        );
        assert!(parse_day("2024-03-02")
            .unwrap()
            .span(parse_day("2024-02-28").unwrap())
            .is_empty());
    }

    #[test]
    fn a_span_is_counted_as_the_days_it_holds_not_as_the_difference() {
        assert_eq!(
            parse_day("2024-02-08")
                .unwrap()
                .days_through(parse_day("2024-02-10").unwrap()),
            3
        );
        assert_eq!(
            parse_day("2024-02-28")
                .unwrap()
                .days_through(parse_day("2024-03-01").unwrap()),
            3
        );
        assert_eq!(
            parse_day("2024-02-08")
                .unwrap()
                .days_through(parse_day("2024-02-08").unwrap()),
            1
        );
        assert_eq!(
            parse_day("2024-02-10")
                .unwrap()
                .days_through(parse_day("2024-02-08").unwrap()),
            -1
        );
    }

    #[test]
    fn a_month_ends_the_day_before_the_next_one_begins() {
        for (month, wanted) in [
            ("2024-02", "2024-02-29"),
            ("2023-02", "2023-02-28"),
            ("2024-04", "2024-04-30"),
            ("2024-12", "2024-12-31"),
            ("2100-12", "2100-12-31"),
        ] {
            let parsed = parse_month(month).expect("a month of the test's own");
            assert_eq!(parsed.last().iso(), wanted, "{month}");
            assert_eq!(parsed.first().iso(), format!("{}-01", month), "{month}");
        }
    }

    #[test]
    fn a_year_the_month_arithmetic_cannot_be_trusted_for_is_refused() {
        let error = parse_month("9999-12").expect_err("a year out of reach");
        assert!(error.contains("9999-12"), "{error}");
        assert!(error.contains("between 2000 and 2100"), "{error}");
        for wrong in ["1999-12", "2101-01", "0001-01"] {
            assert!(parse_month(wrong).is_err(), "parsed {wrong} as a month");
            assert!(
                parse_day(&format!("{wrong}-01")).is_err(),
                "parsed a day of {wrong}"
            );
        }
        assert!(parse_day("1999-12-31").is_err());
        assert!(parse_day("2101-01-01").is_err());
        assert_eq!(
            parse_day("2000-01-01").expect("the first year").iso(),
            "2000-01-01"
        );
        assert_eq!(
            parse_day("2100-12-31").expect("the last year").iso(),
            "2100-12-31"
        );
        // The bound is on what is asked for; the bound of a month at the edge is
        // still the next year's first day, which is where the partition ends.
        assert_eq!(
            parse_month("2100-12")
                .expect("the last month")
                .first_of_next()
                .iso(),
            "2101-01-01"
        );
    }
}
