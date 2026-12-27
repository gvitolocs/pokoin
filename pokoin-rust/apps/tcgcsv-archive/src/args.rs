//! Command line: which input, which days, and where the run's own folder is.
//!
//! There is no argument-parsing crate in the workspace lock file, so this walks
//! `argv` itself: a flag is `--name value` or `--name=value`, a repeated flag is an
//! error, and a flag the subcommand has no use for is refused rather than ignored.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::dates::{parse_day, parse_month, Day, Month};

/// The binary's own name, which is how its errors start.
pub const NAME: &str = "pokoin-tcgcsv-archive";

/// `--seven-zip`, the external program the tool runs and never reads itself.
pub const DEFAULT_PROGRAM: &str = "7z";

/// `--source`, the second half of the key of the row in `history_month_imports`.
pub const DEFAULT_SOURCE: &str = "tcgcsv-archive";

pub const USAGE: &str = "usage: pokoin-tcgcsv-archive inspect (--archives DIR | --unpacked DIR)
             [--from YYYY-MM-DD] [--to YYYY-MM-DD] --work DIR --report FILE [--seven-zip PATH]
       pokoin-tcgcsv-archive sql (--archives DIR | --unpacked DIR) --month YYYY-MM --work DIR
             [--skip-days FILE] [--source NAME] [--seven-zip PATH]";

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
    "--skip-days",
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
    "--skip-days",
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
    /// A file of `YYYY-MM-DD` lines: the days the database already holds.
    pub skip_days: Option<PathBuf>,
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

/// `--source`: a name that survives being written into one SQL string literal.
fn source(given: &Given) -> Result<String, String> {
    let Some(text) = text(given, "--source") else {
        return Ok(DEFAULT_SOURCE.to_string());
    };
    if text.chars().any(|c| (c as u32) < 0x20 || c as u32 == 0x7f) {
        return Err(format!("--source holds a control character: {text:?}"));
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
            Ok(Command::Sql(Sql {
                input,
                work: required(&given, "--work")?,
                seven_zip: program(&given),
                month,
                skip_days: path(&given, "--skip-days"),
                source: source(&given)?,
            }))
        }
        "help" => Err(USAGE.to_string()),
        other if other.starts_with('-') => Err(format!("unknown option {other}\n{USAGE}")),
        other => Err(format!("unknown command {other}\n{USAGE}")),
    }
}

/// The `YYYY-MM-DD` lines of `--skip-days`. An empty line says nothing, and
/// anything that is not a day is refused with its line number, because a day this
/// tool cannot read is a day it would import twice.
pub fn read_skip_days(file: &Path) -> Result<Vec<Day>, String> {
    let shown = file.display().to_string();
    let text = fs::read_to_string(file).map_err(|error| format!("{shown}: {error}"))?;
    let mut days: Vec<Day> = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let day = parse_day(line).map_err(|error| format!("{shown}:{}: {error}", number + 1))?;
        if !days.contains(&day) {
            days.push(day);
        }
    }
    Ok(days)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(args.skip_days, None);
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
            "--skip-days=/s.txt",
        ]))
        .expect("one-word arguments");
        let Command::Sql(args) = parsed else {
            panic!("asked for sql");
        };
        assert_eq!(args.input, Input::Archives(PathBuf::from("/a b")));
        assert_eq!(args.month.first().iso(), "2024-12-01");
        assert_eq!(args.source, "pokefolio-data");
        assert_eq!(args.seven_zip, PathBuf::from("/usr/local/bin/7z"));
        assert_eq!(args.skip_days, Some(PathBuf::from("/s.txt")));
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
        let error = parse(sql_args(&["--report", "/r"])).expect_err("a report in a script");
        assert!(error.contains("sql does not take --report"), "{error}");
        let error = parse(sql_args(&["--from", "2024-02-08"])).expect_err("a span in a month");
        assert!(error.contains("sql does not take --from"), "{error}");
    }

    #[test]
    fn a_flag_is_given_once_and_keeps_its_shape() {
        let error = parse(sql_args(&["--work", "/other"])).expect_err("a flag twice");
        assert!(error.contains("--work is given twice"), "{error}");
        for bad in ["2024-2", "2024-13", "2024-02-08", "yesterday"] {
            let words = argv(&["sql", "--unpacked", "/in", "--month", bad, "--work", "/w"]);
            let error = parse(words).expect_err("{bad} is not a month");
            assert!(error.contains(bad), "{bad} → {error}");
        }
        for bad in ["2024-2-8", "2024-02-30"] {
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
    fn a_source_holds_nothing_that_would_end_its_line() {
        assert_eq!(source(&Given::new()).expect("the default"), DEFAULT_SOURCE);
        let mut given: Given = BTreeMap::new();
        given.insert("--source", "x".to_string());
        assert_eq!(source(&given).expect("a name"), "x");
        given.insert("--source", "a\nb".to_string());
        assert!(source(&given).is_err());
    }

    #[test]
    fn the_days_to_leave_out_are_the_lines_they_are_written_on() {
        let root = Gone::new("skip-days");
        let file = root.path().join("skip.txt");
        fs::write(&file, "2024-02-08\n\n  2024-02-09 \n2024-02-08\n").expect("a file");
        let days = read_skip_days(&file).expect("two days");
        assert_eq!(
            days.iter().map(Day::iso).collect::<Vec<_>>(),
            ["2024-02-08", "2024-02-09"]
        );
        fs::write(&file, "2024-02-08\nno-day\n").expect("a file");
        let error = read_skip_days(&file).expect_err("a line that is not a day");
        assert!(error.contains("skip.txt:2"), "{error}");
        let missing = root.path().join("gone.txt");
        assert!(read_skip_days(&missing).is_err());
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
