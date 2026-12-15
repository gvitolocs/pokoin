//! `pokoin-newset nightly`: the one run that takes a new set from "imported" to
//! "OCR'd, named and laid out", so nobody has to remember the order.
//!
//! The order is the one the two work lists already describe: the OCR list feeds
//! `scripts/western-gpu-ocr.py`, that jsonl feeds
//! `scripts/import-marketplace-card-ocr.py` and the artist names, and the layout
//! list feeds `scripts/artwork-layout.py`. Nothing here reimplements a step: the
//! work lists come from [`worklist`], the names from [`artists`], and the two
//! Python programs run as children with their own arguments and their own log. A
//! step that exits non-zero stops the steps after it *in its own chain* — the
//! layout list never waits on an OCR run — and the run ends non-zero naming the
//! step that died.
//!
//! `--apply` is the only thing that lets a write reach the database, and it
//! reaches exactly the import, the artist names and the layout: `worklist ocr`
//! would also note a blueprint with no picture, and a nightly that notes on its
//! own is a nightly whose `no_picture` count means two different things. Every
//! file the run makes stays under `--run-root`, which is also where the logs go.
//!
//! The plan is built apart from the running of it ([`plan`], [`surviving`],
//! [`summary_line`]) so the unit tests can read the commands and the skip rules
//! without a database or a Python on PATH.

use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command as OsCommand, Stdio};

use crate::args::Mode;
use crate::{artists, db::Db, worklist};

/// The step names, in the order they run. Each is also the name of its log.
pub const STEP_WORKLIST_OCR: &str = "worklist-ocr";
pub const STEP_OCR: &str = "ocr";
pub const STEP_IMPORT: &str = "import";
pub const STEP_ARTISTS: &str = "artists";
pub const STEP_WORKLIST_LAYOUT: &str = "worklist-layout";
pub const STEP_LAYOUT: &str = "layout";

/// The list, the OCR run, the import and the names: one after the other because
/// each reads what the step before it wrote.
pub const CHAIN_OCR: &str = "ocr";
/// The layout list and the classifier over it: never waits on the OCR chain.
pub const CHAIN_LAYOUT: &str = "layout";

/// What the run was told, already parsed. Every path and argument below is derived
/// from these six values and nothing else, which is what makes [`plan`] pure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// Where every file this run writes goes: lists, jsonl, logs.
    pub run_root: PathBuf,
    /// The checkout `scripts/` lives in, and the children's working directory. Every
    /// file a child writes is either passed an explicit run-root path or stays inside
    /// the run root; nothing here writes into the checkout.
    pub repo: PathBuf,
    pub python: PathBuf,
    /// `cpu` or `gpu`, the two `western-gpu-ocr.py --device` accepts.
    pub device: String,
    pub limit: Option<i64>,
    pub apply: bool,
}

impl Options {
    pub fn csv(&self) -> PathBuf {
        self.run_root.join("worklist-ocr.csv")
    }

    pub fn jsonl(&self) -> PathBuf {
        self.run_root.join("ocr.jsonl")
    }

    pub fn layout_file(&self) -> PathBuf {
        self.run_root.join("worklist-layout.txt")
    }

    /// Where a child puts its scratch: passed to every one of them as `TMPDIR`, so a
    /// night that makes temporary files makes them under the run root it was given.
    pub fn tmp(&self) -> PathBuf {
        self.run_root.join("tmp")
    }

    /// Where the layout dry run dumps the verdicts it proposes. The script's own
    /// default is a path inside the checkout, and a nightly writes nothing there.
    pub fn proposals_file(&self) -> PathBuf {
        self.run_root.join("artwork-repair-proposals.csv")
    }

    pub fn log(&self, step: &str) -> PathBuf {
        self.run_root.join(format!("{step}.log"))
    }

    fn script(&self, name: &str) -> String {
        self.repo.join("scripts").join(name).display().to_string()
    }

    /// Only the two work lists: `--limit` bounds the night, and a list cut there is
    /// the whole run after it, because every step after a list reads that file. The
    /// scripts would otherwise cut the same list a second time, and a number they
    /// were handed would mean something other than the night the caller sized.
    fn push_limit(&self, args: &mut Vec<String>) {
        if let Some(n) = self.limit {
            args.push("--limit".to_string());
            args.push(n.to_string());
        }
    }

    fn push_apply(&self, args: &mut Vec<String>) {
        if self.apply {
            args.push("--apply".to_string());
        }
    }
}

/// Who runs the step: this binary itself, or a child process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Program {
    Internal(&'static str),
    External(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub name: &'static str,
    /// The set a per-set call was made for, so a failure can name which one.
    pub subject: Option<String>,
    pub chain: &'static str,
    pub log: PathBuf,
    pub program: Program,
    pub args: Vec<String>,
}

impl Step {
    /// How the step is named: `artists:Sun & Moon` for a per-set call, and every
    /// other step on its own.
    pub fn label(&self) -> String {
        step_label(self.name, self.subject.as_deref())
    }
}

fn string(path: &Path) -> String {
    path.display().to_string()
}

pub fn worklist_ocr_step(options: &Options) -> Step {
    let mut args = vec![
        "--mode".to_string(),
        Mode::Full.name().to_string(),
        "--out".to_string(),
        string(&options.csv()),
    ];
    options.push_limit(&mut args);
    // Never `--apply`, whatever the run was told: see the module document.
    Step {
        name: STEP_WORKLIST_OCR,
        subject: None,
        chain: CHAIN_OCR,
        log: options.log(STEP_WORKLIST_OCR),
        program: Program::Internal(STEP_WORKLIST_OCR),
        args,
    }
}

/// `western-gpu-ocr.py --csv <the list> --out <the jsonl> --device <cpu|gpu>`.
///
/// `--parity all` is not the script's default: it is `even`, which splits the book
/// between two runs of it. A nightly is one run over a list that was just built,
/// so the default would quietly OCR half of it every single night and the odd
/// ct_ids would never be asked about again.
///
/// `--also-done` is the run's own jsonl, not the file the script falls back to when
/// it is not given one: that fallback is a hard-coded path in another checkout, and
/// a nightly that resumed from it would skip cards because some other tree had
/// already read them. The script's `latest_ocr_rows` skips a file that is not there,
/// so the first night needs no empty jsonl made ahead of it.
pub fn ocr_step(options: &Options) -> Step {
    let args = vec![
        options.script("western-gpu-ocr.py"),
        "--csv".to_string(),
        string(&options.csv()),
        "--out".to_string(),
        string(&options.jsonl()),
        "--device".to_string(),
        options.device.clone(),
        "--parity".to_string(),
        "all".to_string(),
        "--also-done".to_string(),
        string(&options.jsonl()),
    ];
    Step {
        name: STEP_OCR,
        subject: None,
        chain: CHAIN_OCR,
        log: options.log(STEP_OCR),
        program: Program::External(options.python.clone()),
        args,
    }
}

pub fn import_step(options: &Options) -> Step {
    let mut args = vec![
        options.script("import-marketplace-card-ocr.py"),
        "--jsonl".to_string(),
        string(&options.jsonl()),
    ];
    options.push_apply(&mut args);
    Step {
        name: STEP_IMPORT,
        subject: None,
        chain: CHAIN_OCR,
        log: options.log(STEP_IMPORT),
        program: Program::External(options.python.clone()),
        args,
    }
}

/// One in-process `artists` call per set on the work list, so the night names the
/// cards that arrived instead of walking the whole artist-less book.
pub fn artists_steps(options: &Options, sets: &[String]) -> Vec<Step> {
    sets.iter()
        .map(|set| {
            let mut args = vec![
                "--ocr-jsonl".to_string(),
                string(&options.jsonl()),
                "--set".to_string(),
                set.clone(),
            ];
            options.push_apply(&mut args);
            Step {
                name: STEP_ARTISTS,
                subject: Some(set.clone()),
                chain: CHAIN_OCR,
                log: options.log(STEP_ARTISTS),
                program: Program::Internal(STEP_ARTISTS),
                args,
            }
        })
        .collect()
}

pub fn worklist_layout_step(options: &Options) -> Step {
    let mut args = vec!["--out".to_string(), string(&options.layout_file())];
    options.push_limit(&mut args);
    Step {
        name: STEP_WORKLIST_LAYOUT,
        subject: None,
        chain: CHAIN_LAYOUT,
        log: options.log(STEP_WORKLIST_LAYOUT),
        program: Program::Internal(STEP_WORKLIST_LAYOUT),
        args,
    }
}

/// `artwork-layout.py --ct-id-file <one ct_id per line>`: the layout list is
/// exactly the file shape that flag reads, so no id is passed on the command line.
/// The dry run's proposals CSV goes under the run root too — its default is a path
/// inside the checkout. A run that was not told `gpu` also gets `--no-gpu`.
pub fn layout_step(options: &Options) -> Step {
    let mut args = vec![
        options.script("artwork-layout.py"),
        "--ct-id-file".to_string(),
        string(&options.layout_file()),
        "--proposals-out".to_string(),
        string(&options.proposals_file()),
    ];
    // `--gpu` is that script's own default, and a nightly must not want the card the
    // Qwen load holds: the artwork stage of the nightly runner learned that the hard
    // way, segfaulting in libamdhip64 every night from 2026-11-08. So the device the
    // caller chose carries the layout pass too, and only `--device gpu` leaves the
    // script on its default.
    if options.device != "gpu" {
        args.push("--no-gpu".to_string());
    }
    options.push_apply(&mut args);
    Step {
        name: STEP_LAYOUT,
        subject: None,
        chain: CHAIN_LAYOUT,
        log: options.log(STEP_LAYOUT),
        program: Program::External(options.python.clone()),
        args,
    }
}

/// The steps a run would take, given what its two work lists turned out to hold.
/// An empty OCR list drops the OCR run, the import and the names — there is
/// nothing to read — and keeps the layout chain, which answers another question
/// and is worth running on its own. An empty layout list drops the classifier.
pub fn plan(
    options: &Options,
    ocr_cards: usize,
    sets: &[String],
    layout_cards: usize,
) -> Vec<Step> {
    let mut steps = vec![worklist_ocr_step(options)];
    if ocr_cards > 0 {
        steps.push(ocr_step(options));
        steps.push(import_step(options));
        steps.extend(artists_steps(options, sets));
    }
    steps.push(worklist_layout_step(options));
    if layout_cards > 0 {
        steps.push(layout_step(options));
    }
    steps
}

/// The steps that still run once the step named `failed` has exited non-zero: the
/// later steps of its chain read what it was to write, so they stop; the other
/// chain never waited for it. A name nothing was planned for stops everything,
/// because the run cannot say what depended on it.
pub fn surviving<'a>(steps: &'a [Step], failed: &str) -> Vec<&'a Step> {
    let Some(at) = steps.iter().position(|step| step.label() == failed) else {
        return Vec::new();
    };
    let chain = steps[at].chain;
    steps
        .iter()
        .skip(at + 1)
        .filter(|step| step.chain != chain)
        .collect()
}

/// What the run did, one `Option` per count: a step that never ran has no number,
/// and `None` prints `-` rather than a figure the run cannot stand behind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub ocr_cards: Option<usize>,
    pub ocr_rows: Option<usize>,
    pub imported: Option<usize>,
    pub artists_accepted: Option<usize>,
    pub artists_noted: Option<usize>,
    pub layout_cards: Option<usize>,
    pub apply: bool,
    /// The step label of the first step that exited non-zero, as `surviving` and the
    /// stderr lines name it. `None` prints `failed=-`: a night with nothing to name.
    pub failed: Option<String>,
}

fn count(value: Option<usize>) -> String {
    value.map_or_else(|| "-".to_string(), |n| n.to_string())
}

/// A step as the report and the summary name it: the step's own label. The per-set
/// artist steps are `artists:<SET>` because they are one step per set, and a report
/// that said only `artists` could not say which set to look at.
pub fn step_label(name: &str, subject: Option<&str>) -> String {
    match subject {
        Some(set) => format!("{name}:{set}"),
        None => name.to_string(),
    }
}

/// The one line the nightly ends with, and the one the nightly report reads.
pub fn summary_line(summary: &Summary) -> String {
    format!(
        "newset nightly: ocr_cards={} ocr_rows={} imported={} artists_accepted={} \
         artists_noted={} layout_cards={} apply={} failed={}",
        count(summary.ocr_cards),
        count(summary.ocr_rows),
        count(summary.imported),
        count(summary.artists_accepted),
        count(summary.artists_noted),
        count(summary.layout_cards),
        summary.apply,
        summary.failed.as_deref().unwrap_or("-"),
    )
}

/// Which counts a step produces, so a failure can blank them. `artists_accepted` and
/// `artists_noted` are one number over every set, so the set that failed takes the
/// pair with it: a count over tonight's sets minus one of them would read as if all
/// of them had been named.
fn blanked(summary: &mut Summary, name: &str) -> Option<usize> {
    let field = match name {
        STEP_OCR => &mut summary.ocr_rows,
        STEP_IMPORT => &mut summary.imported,
        STEP_ARTISTS => {
            let accepted = summary.artists_accepted.take();
            summary.artists_noted = None;
            return accepted;
        }
        STEP_WORKLIST_LAYOUT => &mut summary.layout_cards,
        _ => return None,
    };
    field.take()
}

/// A step exited non-zero: name it once on the summary line — the first failure is the
/// one the night died of — and blank the count it produced together with every count
/// the steps after it in its chain would have produced. A line that printed a number
/// below a dead step would be counting a night that did not happen.
fn died(summary: &mut Summary, failures: &mut Vec<String>, label: &str, error: String) {
    if summary.failed.is_none() {
        summary.failed = Some(label.to_string());
    }
    let name = label.split(':').next().unwrap_or(label);
    blanked(summary, name);
    for later in downstream_of(name) {
        blanked(summary, later);
    }
    failures.push(format!("step {label}: {error}"));
}

/// The steps that read what a step of this name was to produce. The two chains are
/// separate lists: names that died do not void the layout the night counted, and a
/// layout that died does not void the names.
fn downstream_of(name: &str) -> &'static [&'static str] {
    match name {
        STEP_WORKLIST_OCR => &[STEP_OCR, STEP_IMPORT, STEP_ARTISTS],
        STEP_OCR => &[STEP_IMPORT, STEP_ARTISTS],
        STEP_IMPORT => &[STEP_ARTISTS],
        STEP_WORKLIST_LAYOUT => &[STEP_LAYOUT],
        _ => &[],
    }
}

/// The records the OCR file holds that say the card was read: the script writes
/// `ok: false` for a card it opened and could not OCR, and the artists step reads
/// only the ones that say it worked. A count of every line would report work the
/// night did not have.
fn ok_records(path: &Path) -> usize {
    artists::jsonl_records(path)
        .map(|records| records.into_iter().filter(|(_, text)| text.ok).count())
        .unwrap_or(0)
}

/// What this run added to the file: its records after the step less its records
/// before it. The step appends and resumes from the same file, so the file's total
/// is the book, not the night.
fn added_records(before: usize, after: usize) -> usize {
    after.saturating_sub(before)
}

/// The rows the import put in `marketplace_card_ocr`: its own `done written=N`, which it
/// prints only when it wrote. A run without `--apply` stops at `dry-run only` before
/// that line, so its count is unknown rather than zero — `imported=-`, because the night
/// reported what it did not do.
fn imported_count(output: &str) -> Option<usize> {
    let head = "done written=";
    let at = output.rfind(head)?;
    output[at + head.len()..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse::<usize>()
        .ok()
}

/// The ct_ids tonight's list actually holds: the only cards the artist step may
/// decide on, since a note about a card this run never OCR'd would be a lie.
fn listed_ids(listed: &[worklist::Candidate]) -> Vec<i64> {
    listed.iter().map(|card| card.ct_id).collect()
}

/// The sets on the OCR list, once each in name order: the order the per-set
/// `artists` calls are made in.
fn distinct_sets(rows: &[worklist::Candidate]) -> Vec<String> {
    rows.iter()
        .map(|row| row.set_name.clone())
        .collect::<BTreeSet<String>>()
        .into_iter()
        .collect()
}

/// The text of a step as it would be run, kept in its log so a run that died
/// halfway says which command it died in.
fn step_text(step: &Step) -> String {
    let program = match &step.program {
        Program::External(path) => string(path),
        Program::Internal(name) => (*name).to_string(),
    };
    format!("$ {program} {}\n", step.args.join(" "))
}

/// Run one child step: its command line, then its stdout and stderr, all into the
/// step's log. The scratch folder under the run root is handed over as `TMPDIR`, so
/// nothing a child makes temporary lands outside the night that asked for it.
fn run_child(step: &Step, options: &Options) -> Result<(), String> {
    let Program::External(program) = &step.program else {
        return Err(format!("{} is not a child step", step.label()));
    };
    let mut file = std::fs::File::create(&step.log)
        .map_err(|error| format!("cannot write {}: {error}", step.log.display()))?;
    file.write_all(step_text(step).as_bytes())
        .map_err(|error| format!("cannot write {}: {error}", step.log.display()))?;
    let errors = file
        .try_clone()
        .map_err(|error| format!("cannot share {}: {error}", step.log.display()))?;
    let status = OsCommand::new(program)
        .args(&step.args)
        .current_dir(&options.repo)
        .env("TMPDIR", options.tmp())
        .stdin(Stdio::null())
        .stdout(Stdio::from(file))
        .stderr(Stdio::from(errors))
        .status()
        .map_err(|error| {
            format!(
                "cannot start {}: {error} (see {})",
                program.display(),
                step.log.display()
            )
        })?;
    if status.success() {
        return Ok(());
    }
    Err(format!(
        "exited {} (see {})",
        status.code().unwrap_or(-1),
        step.log.display()
    ))
}

fn append_log(path: &Path, line: &str) -> Result<(), String> {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    writeln!(file, "{line}").map_err(|error| format!("cannot write {}: {error}", path.display()))
}

fn read_log(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

/// The connection every step reads. `--apply` asks the writer's own rules first, so
/// a nightly pointed at a database it may not write stops before its first read
/// rather than after its first child.
async fn open_db(apply: bool) -> Result<Db, String> {
    let mut db = Db::open().await?;
    if apply {
        db.require_writable().await?;
    }
    Ok(db)
}

async fn step_worklist_ocr(
    options: &Options,
    db: &mut Db,
) -> Result<Vec<worklist::Candidate>, String> {
    let list = worklist::ocr(db, Mode::Full, &[], options.limit).await?;
    let lines: Vec<String> = list.rows.iter().map(worklist::csv_line).collect();
    worklist::write_out(&options.csv(), &lines)?;
    append_log(
        &options.log(STEP_WORKLIST_OCR),
        &format!(
            "newset worklist-ocr: mode={} singles={} no_picture={} notes=0 out={} apply=false",
            Mode::Full.name(),
            list.rows.len(),
            list.no_picture.len(),
            string(&options.csv()),
        ),
    )?;
    Ok(list.rows)
}

async fn step_worklist_layout(options: &Options, db: &mut Db) -> Result<usize, String> {
    let ids = worklist::layout(db, &[], options.limit).await?;
    let lines: Vec<String> = ids.iter().map(|id| format!("{id}\n")).collect();
    worklist::write_out(&options.layout_file(), &lines)?;
    append_log(
        &options.log(STEP_WORKLIST_LAYOUT),
        &format!(
            "newset worklist-layout: cards={} out={} apply=false",
            ids.len(),
            string(&options.layout_file()),
        ),
    )?;
    Ok(ids.len())
}

/// The names for one set, run in this process rather than as a child of it: the
/// plan the counts come from is what the `artists` subcommand returns. Only the
/// ct_ids of tonight's list are decided on — see [`artists::keep_only`] — so a
/// card that has been artist-less since before this night is left for a run that
/// has actually read it.
/// What the artist step did: the rows it would write when the night is dry, the writes
/// themselves when it is not. Its lines are kept in `echo` rather than only shown, so
/// the caller can file the report of a step that stopped halfway through.
async fn write_plan(
    db: &mut Db,
    plan: &artists::Plan,
    apply: bool,
    echo: &mut artists::Echo,
) -> Result<u8, String> {
    if !apply {
        for line in plan.would_write_lines() {
            echo.say(line);
        }
        return Ok(0);
    }
    let inserted = artists::apply(db, plan, echo).await?;
    artists::refresh_counts(db, inserted, echo).await
}

/// What the artist step files under its own name: the lines it showed on stdout, then
/// the one summary line the night reads. A morning report is written from this file, and
/// a step that named nothing but its own counts would not say what it decided.
fn artist_log_lines(
    set: &str,
    echo: &artists::Echo,
    plan: &artists::Plan,
    apply: bool,
    refresh: u8,
) -> Vec<String> {
    let mut lines = echo.lines().to_vec();
    lines.push(format!(
        "newset artists: set={set} {} refresh={refresh}",
        plan.summary(apply)
    ));
    lines
}

async fn step_artists(
    options: &Options,
    db: &mut Db,
    texts: &mut HashMap<i64, artists::OcrText>,
    set: &str,
    only: &[i64],
) -> Result<(usize, usize), String> {
    let plan = artists::plan(
        db,
        texts,
        &[set.to_string()],
        Some(only),
        // No limit: the list this set came from was cut by the work list already, and
        // cutting the per-set decisions again would drop cards the night had read.
        None,
        false,
    )
    .await?;
    let mut echo = artists::Echo::default();
    let wrote = write_plan(db, &plan, options.apply, &mut echo).await;
    let log = options.log(STEP_ARTISTS);
    match wrote {
        Ok(refresh) => {
            for line in artist_log_lines(set, &echo, &plan, options.apply, refresh) {
                append_log(&log, &line)?;
            }
        }
        // A write that died halfway still said something first: file what it showed and
        // let the summary line wait for a night that has one.
        Err(error) => {
            for line in echo.lines() {
                append_log(&log, line)?;
            }
            return Err(error);
        }
    }
    Ok((plan.accepted.len(), plan.notes.len()))
}

/// The OCR text the names are read from. A jsonl that is not there is an empty
/// book: the OCR run appended nothing because every card on the list already had
/// a row, so there is no credit line to read.
fn ocr_texts(options: &Options) -> HashMap<i64, artists::OcrText> {
    let mut texts: HashMap<i64, artists::OcrText> = HashMap::new();
    let Ok(raw) = std::fs::read_to_string(options.jsonl()) else {
        return texts;
    };
    for (ct_id, text) in artists::jsonl_text(&raw) {
        artists::merge(&mut texts, ct_id, text);
    }
    texts
}

/// Tonight's logs, emptied: a step that does not run tonight must not leave yesterday's
/// report in the run root, where the morning reads it as this night's.
const LOGS: [&str; 6] = [
    STEP_WORKLIST_OCR,
    STEP_OCR,
    STEP_IMPORT,
    STEP_ARTISTS,
    STEP_WORKLIST_LAYOUT,
    STEP_LAYOUT,
];

/// `--run-root`, and nothing else, is where a nightly writes.
fn prepare(options: &Options) -> Result<(), String> {
    for dir in [&options.run_root, &options.tmp()] {
        std::fs::create_dir_all(dir)
            .map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    }
    for name in LOGS {
        let path = options.log(name);
        std::fs::File::create(&path)
            .map_err(|error| format!("cannot start {}: {error}", path.display()))?;
    }
    Ok(())
}

/// Run the nightly. The summary line always goes out last on stdout — a night that
/// died halfway is still a night that has to be reported — and a step that failed
/// comes back as the error, named.
pub async fn run(options: &Options) -> Result<i32, String> {
    prepare(options)?;
    let mut summary = Summary {
        apply: options.apply,
        ..Summary::default()
    };
    let failures = execute(options, &mut summary).await;
    println!("{}", summary_line(&summary));
    if failures.is_empty() {
        return Ok(0);
    }
    Err(format!(
        "nightly: {}; the steps that read its output did not run",
        failures.join("; ")
    ))
}

async fn execute(options: &Options, summary: &mut Summary) -> Vec<String> {
    let mut failures: Vec<String> = Vec::new();
    // Both chains read the writer, so a connection that cannot be made is the two
    // chain heads failing and nothing after either of them running.
    let mut db = match open_db(options.apply).await {
        Ok(db) => db,
        Err(error) => {
            // Neither chain got past its head, so both are named here and only the
            // first of them is the night's `failed=`.
            died(summary, &mut failures, STEP_WORKLIST_OCR, error.clone());
            died(summary, &mut failures, STEP_WORKLIST_LAYOUT, error);
            return failures;
        }
    };
    // a: the OCR list. Its rows are what the names will later be asked about.
    let mut listed: Vec<worklist::Candidate> = Vec::new();
    let mut ocr_dead = false;
    match step_worklist_ocr(options, &mut db).await {
        Ok(list) => {
            summary.ocr_cards = Some(list.len());
            listed = list;
        }
        Err(error) => {
            died(summary, &mut failures, STEP_WORKLIST_OCR, error);
            ocr_dead = true;
        }
    }
    let sets = distinct_sets(&listed);
    let ids = listed_ids(&listed);
    // b: the OCR run over that list. An empty list is not a failure and opens
    // nothing, so the chain after it has nothing to read either.
    let mut read = 0usize;
    if !ocr_dead {
        if listed.is_empty() {
            summary.ocr_rows = None;
        } else {
            let before = ok_records(&options.jsonl());
            match run_child(&ocr_step(options), options) {
                Ok(()) => {
                    read = ok_records(&options.jsonl());
                    summary.ocr_rows = Some(added_records(before, read));
                    if read == before {
                        // The script returns before opening `--out` when its resume book
                        // already holds every card on the list: a step that exited 0 and
                        // read nothing. Silent, until the night's report says so.
                        let why = format!(
                            "newset {STEP_OCR}: {} card(s) listed, {before} readable \
                             record(s) already in {} and none added, so the import and \
                             the names have nothing new to read",
                            listed.len(),
                            string(&options.jsonl()),
                        );
                        eprintln!("{why}");
                        let _ = append_log(&options.log(STEP_OCR), &why);
                    }
                }
                Err(error) => {
                    died(summary, &mut failures, STEP_OCR, error);
                    ocr_dead = true;
                }
            }
        }
    }
    // c and d: the import feeds the artist book, and both read the whole jsonl —
    // what the file holds, not only what this run added to it.
    if !ocr_dead && read > 0 {
        let step = import_step(options);
        match run_child(&step, options) {
            Ok(()) => summary.imported = imported_count(&read_log(&step.log)),
            Err(error) => {
                died(summary, &mut failures, STEP_IMPORT, error);
                ocr_dead = true;
            }
        }
        if !ocr_dead {
            let mut texts = ocr_texts(options);
            let mut accepted = 0usize;
            let mut noted = 0usize;
            let mut names_failed = false;
            for set in &sets {
                match step_artists(options, &mut db, &mut texts, set, &ids).await {
                    Ok((here, notes)) => {
                        accepted += here;
                        noted += notes;
                    }
                    Err(error) => {
                        // The sets after this one are the same step under another name,
                        // and they never ran: the aggregate covers all of tonight's sets
                        // or none, so it is blanked whole rather than reported short.
                        let label = step_label(STEP_ARTISTS, Some(set));
                        died(summary, &mut failures, &label, error);
                        names_failed = true;
                        break;
                    }
                }
            }
            if !names_failed {
                summary.artists_accepted = Some(accepted);
                summary.artists_noted = Some(noted);
            }
        }
    }
    // e and f: the other chain, run whatever the first one did.
    match step_worklist_layout(options, &mut db).await {
        Ok(cards) => {
            summary.layout_cards = Some(cards);
            if cards > 0 {
                if let Err(error) = run_child(&layout_step(options), options) {
                    died(summary, &mut failures, STEP_LAYOUT, error);
                }
            }
        }
        Err(error) => died(summary, &mut failures, STEP_WORKLIST_LAYOUT, error),
    }
    failures
}
