//! Command line: which input, which days, and where the run's own folder is.
//!
//! There is no argument-parsing crate in the workspace lock file, so this walks
//! `argv` itself: a flag is `--name value` or `--name=value`, a repeated flag is an
//! error, and a flag the subcommand has no use for is refused rather than ignored.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::dates::{parse_day, parse_month, Day, Month};

/// The binary's own name, which is how its errors start.
pub const NAME: &str = "pokoin-tcgcsv-archive";

/// `--seven-zip`, the external program the tool runs and never reads itself.
pub const DEFAULT_PROGRAM: &str = "7z";

/// `--source`, the second half of the key of the row in `history_month_imports`.
pub const DEFAULT_SOURCE: &str = "tcgcsv-archive";

/// `--source`: the characters a name of the import row may be built from, and how
/// long it may be. Nothing a quote or a dollar tag could be ended by.
const SOURCE_MAX: usize = 40;

pub const USAGE: &str = "usage: pokoin-tcgcsv-archive inspect (--archives DIR | --unpacked DIR)
             [--from YYYY-MM-DD] [--to YYYY-MM-DD] --work DIR --report FILE [--seven-zip PATH]
       pokoin-tcgcsv-archive sql (--archives DIR | --unpacked DIR) --month YYYY-MM --work DIR
             [--from YYYY-MM-DD] [--to YYYY-MM-DD] [--source NAME] [--seven-zip PATH]";

/// Every flag either subcommand may name.
const OPTIONS: &[&str] = &[
    "--archives",
    "--unpacked",
    "--work",
    "--seven-zip",
    "--report",
    "--from",
    "--to",
    "--month",
    "--source",
];

/// The flags `inspect` has a use for.
const INSPECT: &[&str] = &[
    "--archives",
    "--unpacked",
    "--work",
    "--seven-zip",
    "--report",
    "--from",
    "--to",
];

/// The flags `sql` has a use for.
const SQL: &[&str] = &[
    "--archives",
    "--unpacked",
    "--work",
    "--seven-zip",
    "--month",
    "--from",
    "--to",
    "--source",
];

/// Where the days come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    /// A folder of `prices-YYYY-MM-DD.ppmd.7z`, unpacked one archive at a time.
    Archives(PathBuf),
    /// A folder of `YYYY-MM-DD` day trees, read where they stand.
    Unpacked(PathBuf),
}

impl Input {
    pub fn dir(&self) -> &Path {
        match self {
            Input::Archives(dir) | Input::Unpacked(dir) => dir,
        }
    }

    /// The words an error uses for what was asked for.
    pub fn shown(&self) -> String {
        match self {
            Input::Archives(dir) => format!("--archives {}", dir.display()),
            Input::Unpacked(dir) => format!("--unpacked {}", dir.display()),
        }
    }
}

/// `inspect`: one report and no SQL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inspect {
    pub input: Input,
    pub work: PathBuf,
    pub seven_zip: PathBuf,
    pub report: PathBuf,
    /// The first day to look at; `None` is the earliest day the input holds.
    pub from: Option<Day>,
    /// The last day to look at; `None` is the latest day the input holds.
    pub to: Option<Day>,
}

/// `sql`: one month as one import script.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sql {
    pub input: Input,
    pub work: PathBuf,
    pub seven_zip: PathBuf,
    pub month: Month,
    /// The first day of the month the run is answerable for; the month's own first
    /// day when it is not given.
    pub from: Day,
    /// The last day of the month the run is answerable for; the month's own last day
    /// when it is not given.
    pub to: Day,
    pub source: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Inspect(Inspect),
    Sql(Sql),
}

impl Command {
    pub fn name(&self) -> &'static str {
        match self {
            Command::Inspect(_) => "inspect",
            Command::Sql(_) => "sql",
        }
    }
}

/// What was given, in the order its name sorts to.
type Given = BTreeMap<&'static str, String>;

fn text(given: &Given, name: &str) -> Option<String> {
    given.get(name).cloned()
}

fn path(given: &Given, name: &str) -> Option<PathBuf> {
    text(given, name).map(PathBuf::from)
}

fn required(given: &Given, name: &str) -> Result<PathBuf, String> {
    path(given, name).ok_or_else(|| format!("{name} is required\n{USAGE}"))
}

fn program(given: &Given) -> PathBuf {
    path(given, "--seven-zip").unwrap_or_else(|| PathBuf::from(DEFAULT_PROGRAM))
}

/// `--name value` or `--name=value`, where a value that looks like a flag is the
/// flag's own absence and not its value.
fn value(
    name: &str,
    inline: Option<String>,
    rest: &mut impl Iterator<Item = String>,
) -> Result<String, String> {
    let taken = match inline {
        Some(text) => text,
        None => match rest.next() {
            Some(next) if next.starts_with('-') => {
                return Err(format!("{name} needs a value\n{USAGE}"))
            }
            Some(next) => next,
            None => return Err(format!("{name} needs a value\n{USAGE}")),
        },
    };
    let text = taken.trim().to_string();
    if text.is_empty() {
        return Err(format!("{name} needs a value\n{USAGE}"));
    }
    Ok(text)
}

fn input(given: &Given) -> Result<Input, String> {
    let archives = path(given, "--archives");
    let unpacked = path(given, "--unpacked");
    match (archives, unpacked) {
        (Some(dir), None) => Ok(Input::Archives(dir)),
        (None, Some(dir)) => Ok(Input::Unpacked(dir)),
        (Some(_), Some(_)) => Err(format!("use --archives or --unpacked, not both\n{USAGE}")),
        (None, None) => Err(format!("need --archives DIR or --unpacked DIR\n{USAGE}")),
    }
}

/// `--source`: a name that survives being written into every place the script puts
/// it — a SQL string literal, a `RAISE EXCEPTION` format string and a row of a text
/// column — which the character set below does by not containing anything that
/// would have to be escaped anywhere.
fn source(given: &Given) -> Result<String, String> {
    let Some(text) = text(given, "--source") else {
        return Ok(DEFAULT_SOURCE.to_string());
    };
    let shaped = text.len() <= SOURCE_MAX
        && !text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    if !shaped {
        return Err(format!(
            "--source must be 1 to {SOURCE_MAX} characters of a-z, 0-9 and -, got {text:?}"
        ));
    }
    Ok(text)
}

fn span(given: &Given) -> Result<(Option<Day>, Option<Day>), String> {
    let first = text(given, "--from")
        .map(|text| parse_day(&text))
        .transpose()?;
    let last = text(given, "--to")
        .map(|text| parse_day(&text))
        .transpose()?;
    if let (Some(first), Some(last)) = (first, last) {
        if last < first {
            return Err(format!(
                "--to {} is before --from {}",
                last.iso(),
                first.iso()
            ));
        }
    }
    Ok((first, last))
}

/// `--from` and `--to` of a `sql` run: the days of the month the run is answerable
/// for, which defaults to the whole month. A day of another month is refused: it
/// would ask the run to answer for a day it cannot import and to notice a day that
/// was never meant to be there.
fn expected(given: &Given, month: Month) -> Result<(Day, Day), String> {
    let (from, to) = span(given)?;
    let given_days = [("--from", from), ("--to", to)];
    for (name, day) in given_days {
        if let Some(day) = day {
            if !month.holds(day) {
                return Err(format!(
                    "{name} {} is not a day of month {}\n{USAGE}",
                    day.iso(),
                    month.iso()
                ));
            }
        }
    }
    Ok((
        from.unwrap_or_else(|| month.first()),
        to.unwrap_or_else(|| month.last()),
    ))
}

fn refused(given: &Given, allowed: &[&str], command: &str) -> Result<(), String> {
    for name in OPTIONS {
        if given.contains_key(name) && !allowed.contains(name) {
            return Err(format!("{command} does not take {name}\n{USAGE}"));
        }
    }
    Ok(())
}

pub fn parse(argv: Vec<String>) -> Result<Command, String> {
    let mut rest = argv.into_iter();
    let command = rest.next().ok_or_else(|| USAGE.to_string())?;
    let mut given: Given = BTreeMap::new();
    while let Some(arg) = rest.next() {
        let (name, inline) = match arg.split_once('=') {
            Some((name, value)) => (name, Some(value.to_string())),
            None => (arg.as_str(), None),
        };
        if matches!(name, "--help" | "-h") {
            return Err(USAGE.to_string());
        }
        let Some(known) = OPTIONS.iter().find(|option| *option == &name) else {
            if name.starts_with('-') {
                return Err(format!("unknown option {name}\n{USAGE}"));
            }
            return Err(format!("unknown command {name}\n{USAGE}"));
        };
        let held = value(name, inline, &mut rest)?;
        if given.insert(*known, held).is_some() {
            return Err(format!("{name} is given twice"));
        }
    }
    match command.as_str() {
        "inspect" => {
            refused(&given, INSPECT, "inspect")?;
            let input = input(&given)?;
            let (from, to) = span(&given)?;
            Ok(Command::Inspect(Inspect {
                input,
                work: required(&given, "--work")?,
                seven_zip: program(&given),
                report: required(&given, "--report")?,
                from,
                to,
            }))
        }
        "sql" => {
            refused(&given, SQL, "sql")?;
            let input = input(&given)?;
            let month = match text(&given, "--month") {
                Some(text) => parse_month(&text)?,
                None => return Err(format!("--month is required\n{USAGE}")),
            };
            let (from, to) = expected(&given, month)?;
            Ok(Command::Sql(Sql {
                input,
                work: required(&given, "--work")?,
                seven_zip: program(&given),
                month,
                from,
                to,
                source: source(&given)?,
            }))
        }
        "help" => Err(USAGE.to_string()),
        other if other.starts_with('-') => Err(format!("unknown option {other}\n{USAGE}")),
        other => Err(format!("unknown command {other}\n{USAGE}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| word.to_string()).collect()
    }

    /// A `sql` run of the given flags, on the input and month every such test wants.
    fn sql_args(extra: &[&str]) -> Vec<String> {
        let mut words = argv(&[
            "sql",
            "--unpacked",
            "/in",
            "--month",
            "2024-02",
            "--work",
            "/w",
        ]);
        words.extend(argv(extra));
        words
    }

    /// An `inspect` run of the given flags, over the input every such test wants.
    fn inspect_words(extra: &[&str]) -> Vec<String> {
        let mut words = argv(&[
            "inspect",
            "--unpacked",
            "/in",
            "--work",
            "/w",
            "--report",
            "/r.json",
        ]);
        words.extend(argv(extra));
        words
    }

    /// The days a `sql` run of these flags is answerable for, as `first..last`.
    fn expected_days(extra: &[&str]) -> String {
        let Command::Sql(args) = parse(sql_args(extra)).expect("a complete sql run") else {
            panic!("asked for sql");
        };
        format!("{}..{}", args.from.iso(), args.to.iso())
    }

    #[test]
    fn sql_takes_its_month_and_its_input() {
        let parsed = parse(argv(&[
            "sql",
            "--unpacked",
            "/in",
            "--month",
            "2024-02",
            "--work",
            "/w",
        ]))
        .expect("a complete sql run");
        let Command::Sql(args) = parsed else {
            panic!("asked for sql, got {parsed:?}");
        };
        assert_eq!(args.input, Input::Unpacked(PathBuf::from("/in")));
        assert_eq!(args.month.iso(), "2024-02");
        assert_eq!(args.work, PathBuf::from("/w"));
        assert_eq!(args.seven_zip, PathBuf::from(DEFAULT_PROGRAM));
        assert_eq!(args.source, DEFAULT_SOURCE);
        assert_eq!(args.from.iso(), "2024-02-01");
        assert_eq!(args.to.iso(), "2024-02-29");
    }

    #[test]
    fn an_option_may_be_written_with_a_sign() {
        let parsed = parse(argv(&[
            "sql",
            "--archives=/a b",
            "--month=2024-12",
            "--work=/w",
            "--source=pokefolio-data",
            "--seven-zip=/usr/local/bin/7z",
            "--from=2024-12-02",
        ]))
        .expect("one-word arguments");
        let Command::Sql(args) = parsed else {
            panic!("asked for sql");
        };
        assert_eq!(args.input, Input::Archives(PathBuf::from("/a b")));
        assert_eq!(args.month.first().iso(), "2024-12-01");
        assert_eq!(args.source, "pokefolio-data");
        assert_eq!(args.seven_zip, PathBuf::from("/usr/local/bin/7z"));
        assert_eq!(args.from.iso(), "2024-12-02");
        assert_eq!(args.to.iso(), "2024-12-31");
    }

    #[test]
    fn inspect_spans_the_days_it_is_given() {
        let parsed = parse(inspect_words(&[
            "--from",
            "2024-02-08",
            "--to",
            "2024-02-09",
        ]))
        .expect("a complete inspect run");
        let Command::Inspect(args) = parsed else {
            panic!("asked for inspect");
        };
        assert_eq!(args.report, PathBuf::from("/r.json"));
        assert_eq!(
            args.from.map(|day| day.iso()),
            Some("2024-02-08".to_string())
        );
        assert_eq!(args.to.map(|day| day.iso()), Some("2024-02-09".to_string()));
        let open = parse(inspect_words(&[])).expect("a span of the input's own");
        let Command::Inspect(args) = open else {
            panic!("asked for inspect");
        };
        assert_eq!((args.from, args.to), (None, None));
    }

    #[test]
    fn a_missing_flag_is_named_with_the_usage() {
        for (words, wanted) in [
            (
                argv(&["sql", "--unpacked", "/in", "--work", "/w"]),
                "--month is required",
            ),
            (
                argv(&["sql", "--month", "2024-02", "--work", "/w"]),
                "need --archives DIR or --unpacked DIR",
            ),
            (
                argv(&["sql", "--archives", "/a", "--month", "2024-02"]),
                "--work is required",
            ),
            (
                argv(&["inspect", "--unpacked", "/in", "--work", "/w"]),
                "--report is required",
            ),
        ] {
            let error = parse(words).expect_err("an incomplete run");
            assert!(error.contains(wanted), "{wanted} → {error}");
            assert!(error.contains("usage:"), "{error}");
        }
    }

    #[test]
    fn the_two_inputs_are_one_input() {
        let error = parse(sql_args(&["--archives", "/a"])).expect_err("both inputs");
        assert!(error.contains("not both"), "{error}");
    }

    #[test]
    fn a_flag_of_the_other_subcommand_is_refused() {
        let error = parse(inspect_words(&["--month", "2024-02"])).expect_err("a month in a span");
        assert!(error.contains("inspect does not take --month"), "{error}");
        let error = parse(inspect_words(&["--source", "x"])).expect_err("a name in a report");
        assert!(error.contains("inspect does not take --source"), "{error}");
        let error = parse(sql_args(&["--report", "/r"])).expect_err("a report in a script");
        assert!(error.contains("sql does not take --report"), "{error}");
        let error = parse(sql_args(&["--skip-days", "/s"])).expect_err("a flag that is gone");
        assert!(error.contains("unknown option --skip-days"), "{error}");
    }

    #[test]
    fn a_flag_is_given_once_and_keeps_its_shape() {
        let error = parse(sql_args(&["--work", "/other"])).expect_err("a flag twice");
        assert!(error.contains("--work is given twice"), "{error}");
        for bad in [
            "2024-2",
            "2024-13",
            "2024-02-08",
            "yesterday",
            "1999-12",
            "2101-01",
        ] {
            let words = argv(&["sql", "--unpacked", "/in", "--month", bad, "--work", "/w"]);
            let error = parse(words).expect_err("{bad} is not a month");
            assert!(error.contains(bad), "{bad} → {error}");
        }
        for bad in ["2024-2-8", "2024-02-30", "1999-12-31"] {
            let error = parse(inspect_words(&["--from", bad])).expect_err("{bad} is not a day");
            assert!(error.contains(bad), "{bad} → {error}");
        }
    }

    #[test]
    fn the_span_has_an_order() {
        let error = parse(inspect_words(&[
            "--from",
            "2024-02-09",
            "--to",
            "2024-02-08",
        ]))
        .expect_err("a span that runs back");
        assert!(
            error.contains("--to 2024-02-08 is before --from 2024-02-09"),
            "{error}"
        );
    }

    #[test]
    fn the_days_a_run_is_answerable_for_are_a_week_of_its_own_month() {
        assert_eq!(expected_days(&[]), "2024-02-01..2024-02-29");
        assert_eq!(
            expected_days(&["--from", "2024-02-08", "--to", "2024-02-09"]),
            "2024-02-08..2024-02-09"
        );
        assert_eq!(
            expected_days(&["--from", "2024-02-28"]),
            "2024-02-28..2024-02-29"
        );
        assert_eq!(
            expected_days(&["--to", "2024-02-03"]),
            "2024-02-01..2024-02-03"
        );
        let whole = parse(argv(&[
            "sql",
            "--unpacked",
            "/in",
            "--month",
            "2024-12",
            "--work",
            "/w",
        ]))
        .expect("a month without a span");
        let Command::Sql(args) = whole else {
            panic!("asked for sql");
        };
        assert_eq!(args.from.iso(), "2024-12-01");
        assert_eq!(args.to.iso(), "2024-12-31");
        for (words, wanted) in [
            (
                vec!["--from", "2024-01-31"],
                "2024-01-31 is not a day of month 2024-02",
            ),
            (
                vec!["--to", "2024-03-01"],
                "2024-03-01 is not a day of month 2024-02",
            ),
        ] {
            let error = parse(sql_args(&words)).expect_err("a day of another month");
            assert!(error.contains(wanted), "{wanted} → {error}");
            assert!(error.contains("usage:"), "{error}");
        }
        let error = parse(sql_args(&["--from", "2024-02-09", "--to", "2024-02-08"]))
            .expect_err("a month span that runs back");
        assert!(
            error.contains("--to 2024-02-08 is before --from 2024-02-09"),
            "{error}"
        );
    }

    #[test]
    fn a_source_is_only_what_a_name_of_a_run_may_hold() {
        assert_eq!(source(&Given::new()).expect("the default"), DEFAULT_SOURCE);
        let long = "z".repeat(40);
        let mut given: Given = BTreeMap::new();
        for good in ["x", "tcgcsv-archive", "pokefolio-data", "a0-9", "-x", &long] {
            given.insert("--source", good.to_string());
            assert_eq!(source(&given).expect("a name"), good);
        }
        for bad in [
            "z".repeat(41),
            "TCGCSV".to_string(),
            "tcgcsv archive".to_string(),
            "tcgcsv'-archive".to_string(),
            "$tcgcsv_archive$".to_string(),
            "a\nb".to_string(),
            "a\\b".to_string(),
            String::new(),
            "ünïcode".to_string(),
        ] {
            given.insert("--source", bad.clone());
            let error = source(&given).expect_err("{bad} is not a name of a run");
            assert!(
                error.contains("--source must be 1 to 40 characters"),
                "{error}"
            );
        }
        let too_long = "z".repeat(41);
        let error = parse(sql_args(&["--source", too_long.as_str()]))
            .expect_err("a name too long for a row");
        assert!(
            error.contains("--source must be 1 to 40 characters"),
            "{error}"
        );
        let error = parse(sql_args(&["--source", "$tcgcsv_archive$"]))
            .expect_err("a name that would end the guard it is written beside");
        assert!(
            error.contains("--source must be 1 to 40 characters"),
            "{error}"
        );
    }

    #[test]
    fn nothing_else_is_a_command() {
        assert!(parse(vec![]).is_err());
        let error = parse(argv(&["list", "--work", "/w"])).expect_err("no such subcommand");
        assert!(error.contains("unknown command list"), "{error}");
        let error = parse(argv(&["sql", "--nope"])).expect_err("no such option");
        assert!(error.contains("unknown option --nope"), "{error}");
        let error = parse(argv(&["sql", "--unpacked"])).expect_err("a flag without a value");
        assert!(error.contains("--unpacked needs a value"), "{error}");
        let error =
            parse(argv(&["sql", "--work", "--month", "2024-02"])).expect_err("a flag for a flag");
        assert!(error.contains("--work needs a value"), "{error}");
        for help in ["--help", "-h", "help"] {
            let error = parse(argv(&[help])).expect_err("the usage is not a run");
            assert!(error.contains("usage:"), "{error}");
        }
    }
}
