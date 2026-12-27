//! The `inspect` report: what the input holds, as one JSON document.
//!
//! The document is built from a fixed set of keys in a fixed order and holds nothing
//! of when it was made, so two runs over the same files write the same bytes and a
//! changed input shows up as a changed document.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::dates::Day;
use crate::tree::Tally;

/// One day of the span, whether or not the input had anything for it.
#[derive(Clone, Debug)]
pub struct DayReport {
    pub day: Day,
    /// The archive's file name, or the day folder's name; empty when nothing is there.
    pub file: String,
    pub size_bytes: Option<u64>,
    pub sha256: Option<String>,
    /// What the day held, which a day that failed or is missing does not have.
    pub tally: Option<Tally>,
    /// Why the day was refused, and the reason it is listed at all.
    pub error: Option<String>,
    pub missing: bool,
}

impl DayReport {
    /// A day the input holds nothing for.
    pub fn missing(day: Day) -> DayReport {
        DayReport {
            day,
            file: String::new(),
            size_bytes: None,
            sha256: None,
            tally: None,
            error: None,
            missing: true,
        }
    }

    /// A day that was there and was refused.
    pub fn failed(day: Day, file: String, error: String) -> DayReport {
        DayReport {
            day,
            file,
            size_bytes: None,
            sha256: None,
            tally: None,
            error: Some(error),
            missing: false,
        }
    }

    /// A day that was read to its end.
    pub fn read(
        day: Day,
        file: String,
        size_bytes: Option<u64>,
        sha256: Option<String>,
        tally: Tally,
    ) -> DayReport {
        DayReport {
            day,
            file,
            size_bytes,
            sha256,
            tally: Some(tally),
            error: None,
            missing: false,
        }
    }

    fn number(&self) -> Value {
        Value::String(self.day.iso())
    }

    /// The rows and the groups of the day, each keyed by its category.
    fn counts(tally: &Tally) -> (Value, Value) {
        let mut rows = Map::new();
        let mut groups = Map::new();
        for (category, one) in &tally.categories {
            rows.insert(category.to_string(), Value::from(one.rows));
            groups.insert(category.to_string(), Value::from(one.groups));
        }
        (Value::Object(rows), Value::Object(groups))
    }

    fn written(&self) -> Value {
        let mut day = Map::new();
        day.insert("date".to_string(), self.number());
        if self.missing {
            day.insert("missing".to_string(), Value::Bool(true));
            return Value::Object(day);
        }
        day.insert("file".to_string(), Value::String(self.file.clone()));
        if let Some(error) = &self.error {
            day.insert("error".to_string(), Value::String(error.clone()));
            return Value::Object(day);
        }
        if let Some(size_bytes) = self.size_bytes {
            day.insert("size_bytes".to_string(), Value::from(size_bytes));
        }
        day.insert(
            "sha256".to_string(),
            match &self.sha256 {
                Some(sha256) => Value::String(sha256.clone()),
                None => Value::Null,
            },
        );
        let tally = self
            .tally
            .as_ref()
            .expect("a day that is neither missing nor refused was counted");
        let (rows, groups) = DayReport::counts(tally);
        day.insert("prices_files".to_string(), Value::from(tally.prices_files));
        day.insert("rows".to_string(), rows);
        day.insert("groups".to_string(), groups);
        day.insert("total_rows".to_string(), Value::from(tally.rows));
        day.insert("total_groups".to_string(), Value::from(tally.groups));
        Value::Object(day)
    }
}

/// The rows and the groups of every day, keyed by category.
fn totals(days: &[DayReport]) -> Value {
    let mut rows = Map::new();
    let mut groups = Map::new();
    let mut counted = 0u64;
    let mut files = 0usize;
    let mut missing = 0usize;
    let mut failed = 0usize;
    for day in days {
        if day.missing {
            missing += 1;
            continue;
        }
        if day.error.is_some() {
            failed += 1;
            continue;
        }
        let Some(tally) = &day.tally else {
            continue;
        };
        files += tally.prices_files;
        counted += tally.rows;
        for (category, one) in &tally.categories {
            add(&mut rows, &category.to_string(), one.rows);
            add(&mut groups, &category.to_string(), one.groups);
        }
    }
    let mut all = Map::new();
    all.insert("days".to_string(), Value::from(days.len()));
    all.insert("present".to_string(), Value::from(days.len() - missing));
    all.insert("missing".to_string(), Value::from(missing));
    all.insert("failed".to_string(), Value::from(failed));
    all.insert("prices_files".to_string(), Value::from(files));
    all.insert("rows".to_string(), Value::from(counted));
    all.insert("rows_by_category".to_string(), Value::Object(rows));
    all.insert("groups_by_category".to_string(), Value::Object(groups));
    Value::Object(all)
}

fn add(map: &mut Map<String, Value>, key: &str, more: u64) {
    let held = map.get(key).and_then(Value::as_u64).unwrap_or_default();
    map.insert(key.to_string(), Value::from(held + more));
}

/// The whole document.
pub fn document(input: &str, from: Day, to: Day, days: &[DayReport]) -> Value {
    let mut root = Map::new();
    root.insert("input".to_string(), Value::String(input.to_string()));
    root.insert("from".to_string(), Value::String(from.iso()));
    root.insert("to".to_string(), Value::String(to.iso()));
    root.insert("day_count".to_string(), Value::from(days.len()));
    root.insert(
        "days".to_string(),
        Value::Array(days.iter().map(DayReport::written).collect()),
    );
    root.insert("totals".to_string(), totals(days));
    Value::Object(root)
}

/// What a run did, in the counts the operator reads on standard error.
///
/// These are the counts of what the run *read*. A script that is piped into a live
/// database imports less than that — the pairs the database already holds are left out
/// by the script itself — and the last statement of the script is what says how much.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// The days the span covers (`inspect`) or the run was asked for (`sql`).
    pub days: usize,
    /// The days that were read to their end.
    pub present: usize,
    pub missing: usize,
    /// The days that were there and refused: `inspect` ends non-zero for any of them.
    pub failed: usize,
    pub prices_files: usize,
    pub rows: u64,
    pub groups: u64,
    /// The report `inspect` wrote.
    pub report: Option<PathBuf>,
    /// The paths under `--work` the run was refused to remove. None of them is in the
    /// report, and an otherwise clean run that has one ends non-zero.
    pub left: Vec<String>,
}

impl Summary {
    /// The one line a run ends with, on standard error: the script itself is what
    /// went to standard output, and nothing of this belongs in it.
    pub fn tell(&self, command: &str) {
        eprintln!(
            "{command}: {} of {} days read, {} rows read, {} prices files, {} groups, {} \
             missing, {} failed",
            self.present,
            self.days,
            self.rows,
            self.prices_files,
            self.groups,
            self.missing,
            self.failed,
        );
        if let Some(report) = &self.report {
            eprintln!("{command}: the report is {}", report.display());
        }
    }
}

/// The report file's text and nothing else: the document, then its newline.
pub fn write(path: &Path, value: &Value) -> Result<(), String> {
    let shown = path.display().to_string();
    let text = serde_json::to_string_pretty(value)
        .map_err(|error| format!("{shown}: cannot be written as JSON ({error})"))?;
    fs::write(path, format!("{text}\n")).map_err(|error| format!("{shown}: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::CategoryTally;
    use std::collections::BTreeMap;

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
            fs::create_dir_all(&dir).expect("a temp folder the test can write");
            Gone(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn tally() -> Tally {
        let mut categories = BTreeMap::new();
        categories.insert(3, CategoryTally { rows: 4, groups: 2 });
        categories.insert(85, CategoryTally { rows: 1, groups: 1 });
        Tally {
            prices_files: 3,
            rows: 5,
            groups: 3,
            categories,
        }
    }

    fn days() -> Vec<DayReport> {
        let read = DayReport::read(
            Day::exact("2024-02-08"),
            "prices-2024-02-08.ppmd.7z".to_string(),
            Some(2_000_000),
            Some("aa".to_string()),
            tally(),
        );
        vec![
            read,
            DayReport::missing(Day::exact("2024-02-09")),
            DayReport::failed(
                Day::exact("2024-02-10"),
                "prices-2024-02-10.ppmd.7z".to_string(),
                "results is not an array".to_string(),
            ),
        ]
    }

    fn root() -> Value {
        document(
            "--unpacked /in",
            Day::exact("2024-02-08"),
            Day::exact("2024-02-10"),
            &days(),
        )
    }

    #[test]
    fn a_read_day_carries_its_counts_per_category() {
        let shown = root();
        let first = &shown["days"][0];
        assert_eq!(first["date"], "2024-02-08");
        assert_eq!(first["file"], "prices-2024-02-08.ppmd.7z");
        assert_eq!(first["size_bytes"], 2_000_000);
        assert_eq!(first["sha256"], "aa");
        assert_eq!(first["prices_files"], 3);
        assert_eq!(first["rows"]["3"], 4);
        assert_eq!(first["rows"]["85"], 1);
        assert_eq!(first["groups"]["3"], 2);
        assert_eq!(first["total_rows"], 5);
        assert!(first.get("error").is_none());
    }

    #[test]
    fn a_day_that_is_not_there_is_only_itself() {
        let shown = root();
        assert_eq!(shown["days"][1]["date"], "2024-02-09");
        assert_eq!(shown["days"][1]["missing"], true);
        assert_eq!(shown["days"][1].as_object().expect("an object").len(), 2);
    }

    #[test]
    fn a_day_that_failed_names_the_file_and_the_reason() {
        let shown = root();
        let failed = &shown["days"][2];
        assert_eq!(failed["date"], "2024-02-10");
        assert_eq!(failed["file"], "prices-2024-02-10.ppmd.7z");
        assert_eq!(failed["error"], "results is not an array");
        assert!(failed.get("rows").is_none());
    }

    #[test]
    fn the_totals_add_the_days_up_by_category() {
        let shown = root();
        let totals = &shown["totals"];
        assert_eq!(totals["days"], 3);
        assert_eq!(totals["present"], 2);
        assert_eq!(totals["missing"], 1);
        assert_eq!(totals["failed"], 1);
        assert_eq!(totals["prices_files"], 3);
        assert_eq!(totals["rows"], 5);
        assert_eq!(totals["rows_by_category"]["3"], 4);
        assert_eq!(totals["rows_by_category"]["85"], 1);
        assert_eq!(totals["groups_by_category"]["3"], 2);
    }

    /// The whole document, against what a reader of the tool expects it to say: no key
    /// more, no key less, and nothing of when it was made.
    #[test]
    fn the_document_says_the_days_rows_and_gaps_it_promised() {
        let wanted = serde_json::json!({
            "input": "--unpacked /in",
            "from": "2024-02-08",
            "to": "2024-02-10",
            "day_count": 3,
            "days": [
                {
                    "date": "2024-02-08",
                    "file": "prices-2024-02-08.ppmd.7z",
                    "size_bytes": 2_000_000,
                    "sha256": "aa",
                    "prices_files": 3,
                    "rows": { "3": 4, "85": 1 },
                    "groups": { "3": 2, "85": 1 },
                    "total_rows": 5,
                    "total_groups": 3
                },
                { "date": "2024-02-09", "missing": true },
                {
                    "date": "2024-02-10",
                    "file": "prices-2024-02-10.ppmd.7z",
                    "error": "results is not an array"
                }
            ],
            "totals": {
                "days": 3,
                "present": 2,
                "missing": 1,
                "failed": 1,
                "prices_files": 3,
                "rows": 5,
                "rows_by_category": { "3": 4, "85": 1 },
                "groups_by_category": { "3": 2, "85": 1 }
            }
        });
        assert_eq!(root(), wanted);
    }

    #[test]
    fn the_document_holds_no_moment_the_run_made_it_at() {
        let keys = root()
            .as_object()
            .expect("the report is an object")
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        assert_eq!(
            keys,
            vec!["input", "from", "to", "day_count", "days", "totals"],
            "a report of the same files has to be the same bytes"
        );
    }

    #[test]
    fn the_days_are_listed_in_the_order_the_span_walked_them() {
        let mut back = days();
        back.reverse();
        let shuffled = document(
            "--archives /in",
            Day::exact("2024-02-08"),
            Day::exact("2024-02-10"),
            &back,
        );
        assert_ne!(root()["days"], shuffled["days"], "the day order is ignored");
        assert_eq!(root()["totals"], shuffled["totals"]);
    }

    #[test]
    fn an_unpacked_day_has_no_hash_and_says_so() {
        let one = DayReport::read(
            Day::exact("2024-02-08"),
            "2024-02-08".to_string(),
            None,
            None,
            tally(),
        );
        let shown = one.written();
        assert_eq!(shown["sha256"], Value::Null);
        assert!(shown.get("size_bytes").is_none());
        assert_eq!(shown["file"], "2024-02-08");
    }

    #[test]
    fn the_report_file_holds_the_document_and_nothing_else() {
        let folder = Gone::new("report");
        let file = folder.path().join("report.json");
        write(&file, &root()).expect("a report");
        let text = fs::read_to_string(&file).expect("the report's bytes");
        assert!(text.ends_with('\n'), "{text}");
        let read: Value = serde_json::from_str(&text).expect("valid JSON");
        assert_eq!(read, root());
    }
}
