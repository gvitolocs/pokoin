//! The two runs: `inspect`, which reads the input and says what it holds, and `sql`,
//! which reads the days of a month, checks them, spools their rows and only then writes.
//!
//! `sql` writes its first byte after the last row has been read, so a month that is
//! refused anywhere leaves no script behind. What it does write is one transaction: a
//! script that stops halfway is a script that commits nothing.
//!
//! The two runs answer for different things. `inspect` reports a day it cannot read and
//! goes on, because a report of what is there is still worth having. `sql` refuses the
//! whole month over one bad day, because half a month in a table that cannot hold a
//! duplicate is worse than no month at all.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use crate::archive::{self, Signed};
use crate::args::{Inspect, Sql};
use crate::copy;
use crate::dates::{self, Day};
use crate::report::{self, DayReport, Summary};
use crate::sql::{File, Part, Plan};
use crate::tree::{self, Source, Tally};
use crate::work::Work;

/// How many missing days of a refused span are named in the error.
const NAMED_DAYS: usize = 5;

/// How many days one `inspect` report may walk: a little over eleven years.
const MAX_SPAN_DAYS: i64 = 4_000;

/// The input's days, each with the archive or the tree that holds it, in date order.
type Found = BTreeMap<Day, Source>;

/// One day read: listed and unpacked when it has to be, its tree checked against that
/// listing, its rows handed to `emit` in the order the script writes them.
///
/// An unpacked tree leaves with this call, also when the walk failed: the archive
/// still holds those bytes.
fn through(
    source: &Source,
    day: Day,
    work: &Work,
    program: &Path,
    emit: &mut dyn FnMut(&crate::tree::Row) -> Result<(), String>,
) -> Result<Tally, String> {
    let locator = source.locator(day);
    match source {
        Source::Unpacked { dir } => tree::read_day(dir, day, &locator, emit),
        Source::Archive { path, .. } => {
            let listed = archive::listing(program, path)?;
            let scratch = archive::unpack(program, path, work, day)?;
            let folder = archive::verify(&scratch, day, path, &listed)?;
            tree::read_day(&folder, day, &locator, emit)
        }
    }
}

/// The day's archive hashed, which only `--archives` has. An archive that cannot be
/// read is a day the run cannot answer for, and the hash's own error names it.
fn hashed(source: &Source) -> Result<Option<String>, String> {
    match source.archive_path() {
        Some(path) => archive::sha256_of(path).map(Some),
        None => Ok(None),
    }
}

/// The span `inspect` walks: the one it was given, or the input's own first and last
/// day.
///
/// The whole set of archives is a few years of them, and a report of that many days is
/// a file nobody reads: a run that asks for more than a decade of days is asked to stop.
fn span(args: &Inspect, found: &Found) -> Result<(Day, Day), String> {
    let first = args.from.or_else(|| found.keys().next().copied());
    let last = args.to.or_else(|| found.keys().next_back().copied());
    match (first, last) {
        (Some(first), Some(last)) if last >= first => {
            let days = first.days_through(last);
            if days > MAX_SPAN_DAYS {
                return Err(format!(
                    "{} to {} is {days} days, and a report of one is written for at most \
                     {MAX_SPAN_DAYS} of them: give --from and --to",
                    first.iso(),
                    last.iso()
                ));
            }
            Ok((first, last))
        }
        (Some(first), Some(last)) => Err(format!(
            "the span ends {} before it starts {}",
            last.iso(),
            first.iso()
        )),
        _ => Err(format!(
            "{} holds no day to inspect",
            args.input.dir().display()
        )),
    }
}

/// One day of the input, as far as it got: its counts, or the reason it has none.
fn listed(args: &Inspect, source: &Source, day: Day, work: &Work) -> DayReport {
    let name = source.name(day);
    let size_bytes = source.size_bytes();
    let sha256 = match hashed(source) {
        Ok(sha256) => sha256,
        Err(error) => return DayReport::failed(day, name, error),
    };
    match through(source, day, work, &args.seven_zip, &mut |_| Ok(())) {
        Ok(tally) => DayReport::read(day, name, size_bytes, sha256, tally),
        Err(error) => DayReport::failed(day, name, error),
    }
}

pub fn inspect(args: &Inspect) -> Result<Summary, String> {
    let work = Work::open(&args.work)?;
    let found = tree::sources(&args.input)?;
    let (first, last) = span(args, &found)?;
    let days = first.span(last);
    let mut reports = Vec::with_capacity(days.len());
    let mut summary = Summary::default();
    for day in days {
        let one = match found.get(&day) {
            None => DayReport::missing(day),
            Some(source) => listed(args, source, day, &work),
        };
        match &one.tally {
            Some(tally) => {
                summary.prices_files += tally.prices_files;
                summary.rows += tally.rows;
                summary.groups += tally.groups;
                summary.present += 1;
            }
            None if one.missing => summary.missing += 1,
            None => {
                summary.failed += 1;
                eprintln!(
                    "{}: {}",
                    day.iso(),
                    one.error.as_deref().unwrap_or("refused")
                );
            }
        }
        reports.push(one);
    }
    let document = report::document(&args.input.shown(), first, last, &reports);
    report::write(&args.report, &document)?;
    summary.days = reports.len();
    summary.report = Some(args.report.clone());
    summary.left = work.finish();
    Ok(summary)
}

/// The month, read into the spool file: its rows, its day list and its signature.
///
/// Nothing of the script is written from here, because a month is only worth a script
/// once every one of its days has been read.
fn spooled(
    args: &Sql,
    work: &Work,
    spool: &mut crate::work::Spool,
    summary: &mut Summary,
) -> Result<(Vec<File>, String), String> {
    let found = tree::sources(&args.input)?;
    let expected = complete(args, &found)?;
    let mut files = Vec::new();
    let mut signed = Vec::new();
    for day in expected {
        let source = found
            .get(&day)
            .expect("a day the completeness check asked for");
        let name = source.name(day);
        let sha256 = hashed(source).map_err(|error| format!("{name}: {error}"))?;
        signed.push(Signed {
            name: name.clone(),
            sha256: sha256.clone(),
        });
        summary.days += 1;
        let tally = through(source, day, work, &args.seven_zip, &mut |row| {
            spool.line(&copy::row_line(row))
        })
        .map_err(|error| format!("{name}: {error}"))?;
        summary.prices_files += tally.prices_files;
        summary.rows += tally.rows;
        summary.groups += tally.groups;
        summary.present += 1;
        eprintln!("{name}: {} rows", tally.rows);
        files.push(File { day, name, sha256 });
    }
    Ok((files, archive::signature(&signed)))
}

/// Every calendar day between the run's two days, refused if the input is missing one.
///
/// A month imported from twenty of its twenty-nine days is a month whose import row
/// claims the other nine, and the view would then read nothing for them: the price
/// history would have holes that nobody could tell were ever there.
fn complete(args: &Sql, found: &Found) -> Result<Vec<Day>, String> {
    let wanted = args.from.span(args.to);
    let missing = wanted
        .iter()
        .filter(|day| !found.contains_key(day))
        .copied()
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        let named = missing
            .iter()
            .take(NAMED_DAYS)
            .map(Day::iso)
            .collect::<Vec<_>>()
            .join(", ");
        let rest = if missing.len() > NAMED_DAYS {
            format!(", and {} more", missing.len() - NAMED_DAYS)
        } else {
            String::new()
        };
        return Err(format!(
            "{} has none of the {} day{} between {} and {} ({}{})",
            args.input.shown(),
            missing.len(),
            if missing.len() == 1 { "" } else { "s" },
            args.from.iso(),
            args.to.iso(),
            named,
            rest
        ));
    }
    Ok(wanted)
}

pub fn sql(args: &Sql, out: &mut impl Write) -> Result<Summary, String> {
    let started_at = dates::started_at();
    let work = Work::open(&args.work)?;
    let mut summary = Summary::default();
    let mut spool = work.spool()?;
    let (files, signature) = spooled(args, &work, &mut spool, &mut summary)?;
    spool.flush()?;
    let plan = Plan {
        month: args.month,
        source: args.source.clone(),
        started_at,
        signature,
        files,
    };
    for part in plan.parts() {
        match part {
            Part::Sql(text) => out
                .write_all(text.as_bytes())
                .map_err(|error| format!("cannot write the import script: {error}"))?,
            Part::Rows => copy::write_script_body(spool.path(), out)?,
        }
    }
    out.flush()
        .map_err(|error| format!("cannot write the import script: {error}"))?;
    // The rows are written out of the spool by now, so the folder that held it can go.
    drop(spool);
    summary.left = work.finish();
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::Input;
    use crate::dates::parse_day;
    use std::path::PathBuf;

    /// A folder the test made and removes again, also when the test panics.
    ///
    /// The days live under `tree`, so that the run's own work folder and the report it
    /// writes are not in the input the input's own listing refuses them from.
    struct Gone(PathBuf);

    impl Gone {
        fn new(tag: &str) -> Gone {
            let dir = std::env::temp_dir().join(format!(
                "pokoin-tcgcsv-archive-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|since| since.as_nanos())
                    .unwrap_or(0)
            ));
            std::fs::create_dir_all(&dir).expect("a temp folder the test can write");
            Gone(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }

        fn tree(&self) -> PathBuf {
            self.0.join("tree")
        }

        /// One day of a tree: `prices` files holding the given `results` elements,
        /// written exactly as the test wrote them.
        fn day(&self, day: &str, groups: &[(&str, &str, &[&str])]) {
            for (category, group, elements) in groups {
                let dir = self.tree().join(day).join(category).join(group);
                std::fs::create_dir_all(&dir).expect("a group folder");
                let body = format!(
                    r#"{{"success": true, "errors": [], "results": [{}]}}"#,
                    elements.join(", ")
                );
                std::fs::write(dir.join("prices"), body).expect("a prices file");
            }
        }
    }

    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// One row of a `prices` file, as the file writes it.
    fn one(id: i64) -> String {
        format!(r#"{{"productId": {id}, "subTypeName": "X"}}"#)
    }

    fn sql_args(root: &Gone, month: &str, from: &str, to: &str) -> Sql {
        Sql {
            input: Input::Unpacked(root.tree()),
            work: root.path().join("work"),
            seven_zip: PathBuf::from(crate::args::DEFAULT_PROGRAM),
            month: crate::dates::parse_month(month).expect("a month of the test's own"),
            from: parse_day(from).expect("a day of that month"),
            to: parse_day(to).expect("a day of that month"),
            source: crate::args::DEFAULT_SOURCE.to_string(),
        }
    }

    fn inspect_args(root: &Gone, from: Option<&str>, to: Option<&str>) -> Inspect {
        Inspect {
            input: Input::Unpacked(root.tree()),
            work: root.path().join("work"),
            seven_zip: PathBuf::from(crate::args::DEFAULT_PROGRAM),
            report: root.path().join("report.json"),
            from: from.map(parse_day).transpose().expect("a day"),
            to: to.map(parse_day).transpose().expect("a day"),
        }
    }

    fn report_of(args: &Inspect) -> serde_json::Value {
        let text = std::fs::read_to_string(&args.report).expect("the report the run wrote");
        serde_json::from_str(&text).expect("valid JSON")
    }

    #[test]
    fn the_month_is_spooled_before_a_byte_of_the_script_is_written() {
        let root = Gone::new("run-sql");
        root.day("2024-02-08", &[("3", "100", &[one(1).as_str()])]);
        root.day(
            "2024-02-09",
            &[("85", "7", &[one(2).as_str(), one(3).as_str()])],
        );
        let args = sql_args(&root, "2024-02", "2024-02-08", "2024-02-09");
        let mut out = Vec::new();
        let summary = sql(&args, &mut out).expect("a script");
        let text = String::from_utf8(out).expect("utf-8");
        assert_eq!(
            (summary.days, summary.present, summary.rows, summary.groups),
            (2, 2, 3, 2)
        );
        assert!(text.starts_with(r"\set ON_ERROR_STOP on"), "{text}");
        assert!(text.ends_with("AS pairs_of_a_daily_snapshot;\n"), "{text}");
        let body = text.find("COPY tcgcsv_archive_rows").expect("the copy");
        let first = text
            .find("2024-02-08\t3\t100\t1\tX")
            .expect("the first day");
        let second = text
            .find("2024-02-09\t85\t7\t2\tX")
            .expect("the second day");
        let third = text.find("2024-02-09\t85\t7\t3\tX").expect("the third row");
        assert!(body < first, "the rows came before the COPY");
        assert!(
            first < second && second < third,
            "the rows are out of order"
        );
        assert!(text.contains("\n\\.\n"), "the body does not end");
        assert!(
            text.contains("('2024-02-08', '2024-02-08', NULL)"),
            "the day is not named with the tree it came from: {text}"
        );
    }

    #[test]
    fn a_day_that_refuses_the_month_leaves_no_script_behind() {
        let root = Gone::new("run-refused");
        root.day("2024-02-08", &[("3", "100", &[one(1).as_str()])]);
        root.day("2024-02-09", &[("3", "100", &["3"])]);
        let args = sql_args(&root, "2024-02", "2024-02-08", "2024-02-09");
        let mut out = Vec::new();
        let error = sql(&args, &mut out).expect_err("a file that holds no row");
        assert!(error.contains("2024-02-09/3/100/prices"), "{error}");
        assert!(error.contains("is not an object"), "{error}");
        assert!(out.is_empty(), "a script was written after all: {out:?}");
    }

    #[test]
    fn a_day_of_the_span_that_is_not_there_refuses_the_month_and_names_it() {
        let root = Gone::new("run-incomplete");
        root.day("2024-02-08", &[("3", "100", &[one(1).as_str()])]);
        root.day("2024-02-11", &[("3", "100", &[one(2).as_str()])]);
        let args = sql_args(&root, "2024-02", "2024-02-08", "2024-02-11");
        let mut out = Vec::new();
        let error = sql(&args, &mut out).expect_err("two of the four days are missing");
        assert!(error.contains("has none of the 2 days"), "{error}");
        assert!(error.contains("2024-02-09"), "{error}");
        assert!(error.contains("2024-02-10"), "{error}");
        assert!(error.contains("2024-02-08"), "{error}");
        assert!(error.contains("2024-02-11"), "{error}");
        assert!(out.is_empty(), "a script was written after all: {out:?}");
        // A month asked for whole is refused over the days the input does not hold,
        // and the error stops naming them after a few.
        let whole = sql_args(&root, "2024-02", "2024-02-01", "2024-02-29");
        let error = sql(&whole, &mut out).expect_err("a month that is not all there");
        assert!(error.contains("27 days"), "{error}");
        assert!(error.contains("and 22 more"), "{error}");
    }

    #[test]
    fn a_name_in_the_input_that_is_not_a_day_refuses_the_run() {
        let root = Gone::new("run-stray-tree");
        root.day("2024-02-08", &[("3", "100", &[one(1).as_str()])]);
        std::fs::write(root.tree().join("notes"), b"x").expect("a stray file in the tree root");
        let args = sql_args(&root, "2024-02", "2024-02-08", "2024-02-08");
        let mut out = Vec::new();
        let error = sql(&args, &mut out).expect_err("a tree root that is not only days");
        assert!(error.contains("notes"), "{error}");
        assert!(error.contains("not a YYYY-MM-DD day folder"), "{error}");
        assert!(out.is_empty());
        let seen = inspect_args(&root, None, None);
        let error = inspect(&seen).expect_err("the same name refuses a report");
        assert!(error.contains("notes"), "{error}");
    }

    #[test]
    fn an_archive_name_that_is_not_a_day_refuses_the_run() {
        let root = Gone::new("run-stray-archive");
        let tree = root.tree();
        std::fs::create_dir_all(&tree).expect("the archive folder");
        std::fs::write(tree.join("prices-2024-02-08.ppmd.7z"), b"an archive").expect("an archive");
        std::fs::write(tree.join("prices-2024-02-8.ppmd.7z"), b"an archive")
            .expect("a misnamed archive");
        let args = Sql {
            input: Input::Archives(tree),
            ..sql_args(&root, "2024-02", "2024-02-08", "2024-02-08")
        };
        let mut out = Vec::new();
        let error = sql(&args, &mut out).expect_err("a name that means a day but is not one");
        assert!(error.contains("prices-2024-02-8.ppmd.7z"), "{error}");
        assert!(out.is_empty());
    }

    #[test]
    fn inspect_counts_what_is_there_and_lists_what_is_not() {
        let root = Gone::new("run-inspect");
        root.day(
            "2024-02-08",
            &[
                ("3", "100", &[one(1).as_str()]),
                ("3", "101", &[one(2).as_str(), one(3).as_str()]),
                ("85", "4", &[one(4).as_str()]),
            ],
        );
        let args = inspect_args(&root, Some("2024-02-08"), Some("2024-02-10"));
        let summary = inspect(&args).expect("a report");
        assert_eq!(
            (
                summary.days,
                summary.present,
                summary.missing,
                summary.failed,
                summary.rows,
                summary.prices_files
            ),
            (3, 1, 2, 0, 4, 3)
        );
        let read = report_of(&args);
        assert_eq!(read["from"], "2024-02-08");
        assert_eq!(read["to"], "2024-02-10");
        assert_eq!(read["days"][0]["rows"]["3"], 3);
        assert_eq!(read["days"][0]["rows"]["85"], 1);
        assert_eq!(read["days"][0]["groups"]["3"], 2);
        assert_eq!(read["days"][0]["sha256"], serde_json::Value::Null);
        assert_eq!(read["days"][1]["missing"], true);
        assert_eq!(read["days"][2]["missing"], true);
        assert_eq!(read["totals"]["rows"], 4);
        assert_eq!(read["totals"]["missing"], 2);
    }

    #[test]
    fn a_refused_day_is_listed_with_its_error_and_the_run_goes_on() {
        let root = Gone::new("run-inspect-failed");
        root.day("2024-02-08", &[("3", "100", &[one(1).as_str()])]);
        root.day("2024-02-09", &[("3", "100", &["3"])]);
        let args = inspect_args(&root, None, None);
        let summary = inspect(&args).expect("a report of a day that was refused");
        assert_eq!(
            (
                summary.days,
                summary.present,
                summary.missing,
                summary.failed
            ),
            (2, 1, 0, 1)
        );
        let read = report_of(&args);
        assert_eq!(read["days"][0]["file"], "2024-02-08");
        assert_eq!(read["days"][1]["file"], "2024-02-09");
        let error = read["days"][1]["error"].as_str().expect("an error");
        assert!(error.contains("is not an object"), "{error}");
        assert_eq!(read["totals"]["rows"], 1);
        assert_eq!(read["totals"]["failed"], 1);
    }

    #[test]
    fn an_input_of_no_days_at_all_says_so() {
        let root = Gone::new("run-nothing");
        std::fs::create_dir_all(root.tree()).expect("the tree folder");
        let args = inspect_args(&root, None, None);
        let error = inspect(&args).expect_err("nothing to inspect");
        assert!(error.contains("holds no day to inspect"), "{error}");
    }

    #[test]
    fn a_report_of_more_days_than_one_run_makes_is_refused() {
        let root = Gone::new("run-long-span");
        root.day("2024-02-08", &[("3", "100", &[one(1).as_str()])]);
        // Eleven years of days: a little over the cap, wherever the leap days fall.
        let args = inspect_args(&root, Some("2024-02-08"), Some("2035-02-08"));
        let error = inspect(&args).expect_err("a span of four thousand days and more");
        assert!(error.contains("at most 4000"), "{error}");
        assert!(error.contains("--from and --to"), "{error}");
        assert!(
            !args.report.exists(),
            "a report was written for a refused span"
        );
        // Ten years of them is inside the cap, and is a report of every day between.
        let near = inspect_args(&root, Some("2024-02-08"), Some("2034-02-08"));
        let summary = inspect(&near).expect("a span the cap lets through");
        assert!(summary.days > 3600 && summary.days < 4001, "{summary:?}");
        assert_eq!(summary.missing, summary.days - 1);
    }

    #[test]
    fn a_program_that_is_not_there_is_the_end_of_the_month() {
        let root = Gone::new("run-no-program");
        let tree = root.tree();
        std::fs::create_dir_all(&tree).expect("the archive folder");
        std::fs::write(
            tree.join(crate::tree::archive_name(
                parse_day("2024-02-08").expect("a day"),
            )),
            b"not a 7z file at all",
        )
        .expect("a stand-in archive");
        let args = Sql {
            input: Input::Archives(tree),
            seven_zip: PathBuf::from("/nonexistent/7z"),
            ..sql_args(&root, "2024-02", "2024-02-08", "2024-02-08")
        };
        let mut out = Vec::new();
        let error = sql(&args, &mut out).expect_err("a program that does not exist");
        assert!(
            error.contains("cannot start the external program"),
            "{error}"
        );
        assert!(error.contains("/nonexistent/7z"), "{error}");
        assert!(error.contains("prices-2024-02-08.ppmd.7z"), "{error}");
        assert!(out.is_empty());
    }
}
