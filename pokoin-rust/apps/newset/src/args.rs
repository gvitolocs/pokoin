//! Command line: `pokoin-newset <verb> [<sub>] [flags]`, hand-rolled like the
//! other one-shot apps in this workspace.

use std::path::PathBuf;

use chrono::NaiveDate;

pub const NAME: &str = "pokoin-newset";

pub const USAGE: &str = concat!(
    "usage: pokoin-newset worklist ocr --mode full|footer --out FILE \
     [--set NAME]... [--limit N] [--apply]\n",
    "       pokoin-newset worklist layout --out FILE [--set NAME]... [--limit N]\n",
    "       pokoin-newset artists [--ocr-jsonl FILE]... [--from-table] \
     [--set NAME]... [--limit N] [--apply]\n",
    "       pokoin-newset report [--set NAME]... [--since YYYY-MM-DD] [--json]\n",
    "       pokoin-newset nightly --run-root DIR [--repo DIR] [--python PATH] \
     [--device cpu|gpu] [--limit N] [--apply]\n",
    "       pokoin-newset upstream [--json] [--state FILE] [--write-state] \
     [--from-file FILE] [--db-snapshot FILE] [--bridge-host HOST] [--bridge-script PATH] \
     [--db-container NAME] [--repo DIR] [--pokemon-only] [--recent-days N]\n",
    "\n",
    "worklist ocr  writes the nine-column CSV scripts/western-gpu-ocr.py --csv\n",
    "              reads. --mode full is western/american/french singles never\n",
    "              OCR'd, --mode footer is every other nationality with no artist.\n",
    "              --apply also notes a blueprint with no stored picture.\n",
    "              A missing-text note re-lists its card after thirty days; an\n",
    "              unknown name waits for a human and a missing picture for a scan.\n",
    "worklist layout  one ct_id per line: a version with no stored art layout.\n",
    "artists     assigns artists from OCR credit lines: the credit's leading words are\n",
    "              the artist when the book holds them, whatever the words look like;\n",
    "              otherwise the credit is cut to its name head — a set stamp, the card's\n",
    "              own name or the text below the name ends it — and that head is written\n",
    "              when the book holds it exactly, as one trusted word, family name first,\n",
    "              as a truncated given name, or one word a letter or two from a known\n",
    "              name. Only an exact name is trusted outright: a head a guessing rule\n",
    "              read is written under the review bar, and match_reason says which rule.\n",
    "              A head that fits two known names is nobody's: the card is noted.\n",
    "              --ocr-jsonl may be repeated; --from-table also reads\n",
    "              marketplace_card_ocr. Writes nothing without --apply.\n",
    "report      per-set readiness counts; exit 1 when a single has neither an\n",
    "              artist nor an artist note.\n",
    "nightly     the whole queue in one run: the OCR work list, the OCR over it,\n",
    "              that jsonl's import, the artists it implies and the artwork\n",
    "              layout. Every file it writes — the two lists, the jsonl, one log\n",
    "              per step — goes under --run-root. --repo is the checkout scripts/\n",
    "              lives in (the current directory) and --python its interpreter\n",
    "              (python3). --device is the OCR script's own and it carries the\n",
    "              layout pass too (cpu asks that script for --no-gpu), because a\n",
    "              nightly must not want the GPU the Qwen load holds. A step that\n",
    "              exits non-zero stops the steps after it in its\n",
    "              own chain — the layout list never waits on an OCR run — and the\n",
    "              run ends non-zero naming it. Writes nothing without --apply.\n",
    "upstream    what CardTrader lists that Pokoin does not hold: the expansions of the\n",
    "              sixteen tracked games whose id is in no raw table, plus the Pokémon\n",
    "              sets imported recently that never reached the catalog or have no\n",
    "              symbol file in the checkout. Read-only — the two CardTrader GETs go\n",
    "              through the fetch bridge on Oracle (--bridge-host, --bridge-script)\n",
    "              and the database reads through psql in --db-container — and the only\n",
    "              file it writes is --state, and only with --write-state. That state is\n",
    "              what makes an id *new* rather than merely absent, so the first run\n",
    "              reports the recent id window instead of every old promo set; point it\n",
    "              somewhere else with --state to keep two histories. --from-file and\n",
    "              --db-snapshot replace the live reads with JSON, for a run that is\n",
    "              deterministic and needs no host. --json prints the whole report.\n",
    "\n",
    "--limit N cuts the printed work list after ordering (0 is no cut).\n",
    "The database URL comes from the environment (MARKETPLACE_WRITER_DATABASE_URL,\n",
    "or NEWSET_TEST_DATABASE_URL when that is unset) and never from here.",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Western, American and French singles with no OCR row, or one whose note has
    /// aged past the thirty-day expiry.
    Full,
    /// Every other nationality with no artist row and no live `artist` note.
    Footer,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Footer => "footer",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Help,
    Version,
    WorklistOcr {
        mode: Mode,
        out: PathBuf,
        sets: Vec<String>,
        limit: Option<i64>,
        apply: bool,
    },
    WorklistLayout {
        out: PathBuf,
        sets: Vec<String>,
        limit: Option<i64>,
    },
    Artists {
        jsonl: Vec<PathBuf>,
        from_table: bool,
        sets: Vec<String>,
        limit: Option<i64>,
        apply: bool,
    },
    Report {
        sets: Vec<String>,
        since: NaiveDate,
        json: bool,
    },
    /// The whole queue in one run; every option it has is described by
    /// `crate::nightly`, which turns it into the steps.
    Nightly {
        run_root: PathBuf,
        repo: PathBuf,
        python: PathBuf,
        device: String,
        limit: Option<i64>,
        apply: bool,
    },
    /// The CardTrader-vs-Pokoin expansion check; every option is `crate::upstream`'s
    /// own, including the defaults it carries.
    Upstream {
        json: bool,
        state: Option<PathBuf>,
        write_state: bool,
        from_file: Option<PathBuf>,
        db_snapshot: Option<PathBuf>,
        bridge_host: String,
        bridge_script: PathBuf,
        db_container: String,
        db_host: Option<String>,
        repo: PathBuf,
        pokemon_only: bool,
        recent_days: i64,
    },
}

impl Command {
    /// The `<subcommand>` of the final summary line.
    pub fn summary_key(&self) -> &'static str {
        match self {
            Self::Help | Self::Version => "help",
            Self::WorklistOcr { .. } => "worklist-ocr",
            Self::WorklistLayout { .. } => "worklist-layout",
            Self::Artists { .. } => "artists",
            Self::Report { .. } => "report",
            Self::Nightly { .. } => "nightly",
            Self::Upstream { .. } => "upstream",
        }
    }

    /// Whether the command is allowed to change anything. For `upstream` the only
    /// thing it can change is its own state file: no command here writes a database
    /// that `upstream` reads, and it never writes CardTrader at all.
    pub fn writes(&self) -> bool {
        match self {
            Self::WorklistOcr { apply, .. }
            | Self::Artists { apply, .. }
            | Self::Nightly { apply, .. } => *apply,
            Self::Upstream { write_state, .. } => *write_state,
            _ => false,
        }
    }
}

/// True for anything that reads like a connection string: the URL must come from
/// the environment, so a token that looks like one is refused, not ignored.
fn looks_like_url(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    lower.contains("://")
        || lower.starts_with("postgres:")
        || lower.starts_with("postgresql:")
        || (lower.contains('@') && lower.contains(':'))
        || lower.contains("dbname=")
        || lower.contains("sslmode=")
}

/// `YYYY-MM-DD`, the only shape `--since` takes.
fn parse_date(value: &str) -> Result<NaiveDate, String> {
    NaiveDate::parse_from_str(value.trim(), "%Y-%m-%d")
        .map_err(|_| format!("--since needs YYYY-MM-DD, got {value}"))
}

/// The two devices `scripts/western-gpu-ocr.py --device` accepts, spelled as it
/// spells them: the value goes to the child unchanged.
fn parse_device(value: &str) -> Result<String, String> {
    match value.trim() {
        "cpu" | "gpu" => Ok(value.trim().to_string()),
        other => Err(format!("--device is cpu or gpu, got {other}")),
    }
}

/// The default report window: the last 60 days, as the brief defines it.
pub const DEFAULT_WINDOW_DAYS: i64 = 60;

pub fn default_since(today: NaiveDate) -> NaiveDate {
    today - chrono::Duration::days(DEFAULT_WINDOW_DAYS)
}

fn needed<'a>(flag: &str, next: Option<&'a String>) -> Result<&'a str, String> {
    next.map(String::as_str)
        .ok_or_else(|| format!("{flag} needs a value"))
}

fn parse_limit(flag: &str, value: &str) -> Result<Option<i64>, String> {
    let parsed: i64 = value
        .trim()
        .parse()
        .map_err(|_| format!("{flag} needs a whole number, got {value}"))?;
    if parsed < 0 {
        return Err(format!("{flag} needs a whole number, got {value}"));
    }
    // 0 means "no cut", the way the OCR programs read their own --limit.
    Ok(if parsed == 0 { None } else { Some(parsed) })
}

/// The `--recent-days` window: a whole number of days and at least one, because zero
/// days asks the writer for nothing and then reports "nothing to integrate".
fn parse_recent_days(flag: &str, value: &str) -> Result<i64, String> {
    let parsed: i64 = value
        .trim()
        .parse()
        .map_err(|_| format!("{flag} needs a whole number of days, got {value}"))?;
    if parsed < 1 {
        return Err(format!("{flag} needs a whole number of days, got {value}"));
    }
    Ok(parsed)
}

pub fn parse(argv: Vec<String>) -> Result<Command, String> {
    for token in &argv {
        if looks_like_url(token) {
            return Err(
                "a database URL does not belong on the command line: it comes from \
                 MARKETPLACE_WRITER_DATABASE_URL (or NEWSET_TEST_DATABASE_URL)"
                    .to_string(),
            );
        }
    }
    let mut words = argv.iter();
    let Some(verb) = words.next() else {
        return Err(USAGE.to_string());
    };
    match verb.as_str() {
        "--help" | "-h" | "help" => Ok(Command::Help),
        "--version" | "version" => Ok(Command::Version),
        "worklist" => {
            let Some(kind) = words.next() else {
                return Err("worklist needs ocr or layout".to_string());
            };
            // The verb is checked before the flags: `worklist nothing --out X`
            // must say the list is not one of the two, not complain about --out.
            if !matches!(kind.as_str(), "ocr" | "layout") {
                return Err(format!("worklist is ocr or layout, not {kind}"));
            }
            let (mut out, mut sets, mut limit, mut apply, mut mode) =
                (None, Vec::new(), None, false, None);
            while let Some(word) = words.next() {
                match word.as_str() {
                    "--out" => out = Some(PathBuf::from(needed(word, words.next())?)),
                    "--set" => sets.push(needed(word, words.next())?.to_string()),
                    "--limit" => limit = parse_limit(word, needed(word, words.next())?)?,
                    "--apply" => apply = true,
                    "--mode" => {
                        mode = Some(match needed(word, words.next())? {
                            "full" => Mode::Full,
                            "footer" => Mode::Footer,
                            other => return Err(format!("--mode is full or footer, got {other}")),
                        })
                    }
                    other => return Err(format!("unknown flag for worklist {kind}: {other}")),
                }
            }
            let out = out.ok_or("worklist needs --out FILE")?;
            match kind.as_str() {
                "ocr" => {
                    let mode = mode.ok_or("worklist ocr needs --mode full|footer")?;
                    Ok(Command::WorklistOcr {
                        mode,
                        out,
                        sets,
                        limit,
                        apply,
                    })
                }
                "layout" => {
                    if apply {
                        return Err(
                            "worklist layout writes no notes, so it takes no --apply".to_string()
                        );
                    }
                    if mode.is_some() {
                        return Err("worklist layout has no --mode".to_string());
                    }
                    Ok(Command::WorklistLayout { out, sets, limit })
                }
                other => Err(format!("worklist is ocr or layout, not {other}")),
            }
        }
        "artists" => {
            let (mut jsonl, mut from_table, mut sets, mut limit, mut apply) =
                (Vec::new(), false, Vec::new(), None, false);
            while let Some(word) = words.next() {
                match word.as_str() {
                    "--ocr-jsonl" => {
                        jsonl.push(PathBuf::from(needed(word, words.next())?));
                    }
                    "--from-table" => from_table = true,
                    "--set" => sets.push(needed(word, words.next())?.to_string()),
                    "--limit" => limit = parse_limit(word, needed(word, words.next())?)?,
                    "--apply" => apply = true,
                    other => return Err(format!("unknown flag for artists: {other}")),
                }
            }
            if jsonl.is_empty() && !from_table {
                return Err(
                    "artists needs at least one --ocr-jsonl FILE, or --from-table".to_string(),
                );
            }
            Ok(Command::Artists {
                jsonl,
                from_table,
                sets,
                limit,
                apply,
            })
        }
        "report" => {
            let (mut sets, mut since, mut json) = (Vec::new(), None, false);
            while let Some(word) = words.next() {
                match word.as_str() {
                    "--set" => sets.push(needed(word, words.next())?.to_string()),
                    "--since" => since = Some(parse_date(needed(word, words.next())?)?),
                    "--json" => json = true,
                    other => return Err(format!("unknown flag for report: {other}")),
                }
            }
            let since = match since {
                Some(value) => value,
                None => default_since(chrono::Utc::now().date_naive()),
            };
            Ok(Command::Report { sets, since, json })
        }
        "nightly" => {
            // The defaults are the nightly stage's own: this checkout's scripts,
            // the interpreter on PATH, and the CPU, because a nightly that wanted
            // the 7900 XTX would queue behind Qwen every morning.
            let (mut run_root, mut repo, mut python) =
                (None, PathBuf::from("."), PathBuf::from("python3"));
            let (mut device, mut limit, mut apply) = ("cpu".to_string(), None, false);
            while let Some(word) = words.next() {
                match word.as_str() {
                    // `pokoin-newset nightly --help` is how the nightly stage's own
                    // options are read, so it prints them instead of refusing.
                    "--help" | "-h" => return Ok(Command::Help),
                    "--run-root" => run_root = Some(PathBuf::from(needed(word, words.next())?)),
                    "--repo" => repo = PathBuf::from(needed(word, words.next())?),
                    "--python" => python = PathBuf::from(needed(word, words.next())?),
                    "--device" => device = parse_device(needed(word, words.next())?)?,
                    "--limit" => limit = parse_limit(word, needed(word, words.next())?)?,
                    "--apply" => apply = true,
                    other => return Err(format!("unknown flag for nightly: {other}")),
                }
            }
            let run_root = run_root.ok_or("nightly needs --run-root DIR")?;
            Ok(Command::Nightly {
                run_root,
                repo,
                python,
                device,
                limit,
                apply,
            })
        }
        "upstream" => {
            // Every default is the host and path `docs/NEW_SET_IMPORT.md` names, so
            // the bare word is the whole check.
            let (mut json, mut state, mut write_state) = (false, None, false);
            let (mut from_file, mut db_snapshot) = (None, None);
            let (mut bridge_host, mut bridge_script) = (
                crate::upstream::DEFAULT_BRIDGE_HOST.to_string(),
                PathBuf::from(crate::upstream::DEFAULT_BRIDGE_SCRIPT),
            );
            let (mut db_container, mut db_host, mut repo) = (
                crate::upstream::DEFAULT_DB_CONTAINER.to_string(),
                None,
                PathBuf::from("."),
            );
            let (mut pokemon_only, mut recent_days) = (false, crate::upstream::DEFAULT_RECENT_DAYS);
            while let Some(word) = words.next() {
                match word.as_str() {
                    // As with `nightly`, the flags are many enough that the binary is
                    // where the stage reads them from.
                    "--help" | "-h" => return Ok(Command::Help),
                    "--json" => json = true,
                    "--state" => state = Some(PathBuf::from(needed(word, words.next())?)),
                    "--write-state" => write_state = true,
                    "--from-file" => from_file = Some(PathBuf::from(needed(word, words.next())?)),
                    "--db-snapshot" => {
                        db_snapshot = Some(PathBuf::from(needed(word, words.next())?));
                    }
                    "--bridge-host" => bridge_host = needed(word, words.next())?.to_string(),
                    "--bridge-script" => {
                        bridge_script = PathBuf::from(needed(word, words.next())?);
                    }
                    "--db-container" => db_container = needed(word, words.next())?.to_string(),
                    "--db-host" => db_host = Some(needed(word, words.next())?.to_string()),
                    "--repo" => repo = PathBuf::from(needed(word, words.next())?),
                    "--pokemon-only" => pokemon_only = true,
                    "--recent-days" => {
                        recent_days = parse_recent_days(word, needed(word, words.next())?)?;
                    }
                    other => return Err(format!("unknown flag for upstream: {other}")),
                }
            }
            Ok(Command::Upstream {
                json,
                state,
                write_state,
                from_file,
                db_snapshot,
                bridge_host,
                bridge_script,
                db_container,
                db_host,
                repo,
                pokemon_only,
                recent_days,
            })
        }
        other => Err(format!(
            "unknown command {other}\n\n{USAGE}\nhint: did you mean 'lane exec {NAME} {other}'?"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(rest: &[&str]) -> Vec<String> {
        rest.iter().map(|w| (*w).to_string()).collect()
    }

    #[test]
    fn upstream_needs_no_argument_at_all() {
        // The bare word is the whole check, so a cron line can be one word long.
        assert_eq!(
            parse(words(&["upstream"])).unwrap(),
            Command::Upstream {
                json: false,
                state: None,
                write_state: false,
                from_file: None,
                db_snapshot: None,
                bridge_host: crate::upstream::DEFAULT_BRIDGE_HOST.to_string(),
                bridge_script: PathBuf::from(crate::upstream::DEFAULT_BRIDGE_SCRIPT),
                db_container: crate::upstream::DEFAULT_DB_CONTAINER.to_string(),
                db_host: None,
                repo: PathBuf::from("."),
                pokemon_only: false,
                recent_days: crate::upstream::DEFAULT_RECENT_DAYS,
            }
        );
        let parsed = parse(words(&["upstream"])).unwrap();
        assert_eq!(parsed.summary_key(), "upstream");
        assert!(!parsed.writes(), "read-only until --write-state");
        assert!(
            USAGE.contains("pokoin-newset upstream [--json] [--state FILE]"),
            "the usage names the flags a cron line needs"
        );
    }

    #[test]
    fn upstream_keeps_the_files_hosts_and_the_window_it_is_given() {
        let parsed = parse(words(&[
            "upstream",
            "--json",
            "--state",
            "/var/lib/poko/upstream.json",
            "--write-state",
            "--from-file",
            "/tmp/live.json",
            "--db-snapshot",
            "/tmp/db.json",
            "--bridge-host",
            "oracle",
            "--bridge-script",
            "/opt/bridge.py",
            "--db-container",
            "pokoin-writer",
            "--db-host",
            "nes@192.168.178.47",
            "--repo",
            "/srv/pokoin-web",
            "--pokemon-only",
            "--recent-days",
            "30",
        ]))
        .unwrap();
        match &parsed {
            Command::Upstream {
                json,
                state,
                write_state,
                from_file,
                db_snapshot,
                bridge_host,
                bridge_script,
                db_container,
                db_host,
                repo,
                pokemon_only,
                recent_days,
            } => {
                assert!(*json && *write_state && *pokemon_only);
                assert_eq!(state, &Some(PathBuf::from("/var/lib/poko/upstream.json")));
                assert_eq!(from_file, &Some(PathBuf::from("/tmp/live.json")));
                assert_eq!(db_snapshot, &Some(PathBuf::from("/tmp/db.json")));
                assert_eq!(bridge_host, "oracle");
                assert_eq!(bridge_script, &PathBuf::from("/opt/bridge.py"));
                assert_eq!(db_container, "pokoin-writer");
                assert_eq!(db_host, &Some("nes@192.168.178.47".to_string()));
                assert_eq!(repo, &PathBuf::from("/srv/pokoin-web"));
                assert_eq!(*recent_days, 30);
            }
            other => panic!("{other:?}"),
        }
        assert!(parsed.writes(), "--write-state is a write");
        // The flags take values in any order, and a repeated one keeps the last.
        match parse(words(&[
            "upstream",
            "--recent-days",
            "7",
            "--json",
            "--recent-days",
            "3",
        ]))
        .unwrap()
        {
            Command::Upstream {
                json, recent_days, ..
            } => {
                assert!(json);
                assert_eq!(recent_days, 3);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            parse(words(&["upstream", "--help"])).unwrap(),
            Command::Help
        );
    }

    #[test]
    fn upstream_refuses_a_window_that_is_not_days() {
        for value in ["0", "-1", "two", "1.5", ""] {
            let error = parse(words(&["upstream", "--recent-days", value])).unwrap_err();
            assert!(
                error.contains("--recent-days needs a whole number"),
                "{value}: {error}"
            );
        }
        // A flag that takes a path needs one, and an unknown flag is refused rather
        // than quietly ignored.
        let error = parse(words(&["upstream", "--state"])).unwrap_err();
        assert!(error.contains("--state needs a value"), "{error}");
        let error = parse(words(&["upstream", "--apply"])).unwrap_err();
        assert!(error.contains("unknown flag for upstream"), "{error}");
        // A database URL is refused before the verb is ever read.
        let error = parse(words(&["upstream", "--state", "postgres://u:p@h/d"])).unwrap_err();
        assert!(
            error.contains("does not belong on the command line"),
            "{error}"
        );
    }
}
