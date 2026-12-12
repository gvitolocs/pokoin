//! cdn-reassign: move leftover scan bytes from one ct_id key to another.
//!
//! The pictures of a set can be stored one card late: card n holds the scan of
//! card n-1. `apply` gives a card the bytes of the card before it, under its own
//! name and once more under the new name the map gives it; `undo` takes both
//! back. `backup` snapshots the files first, `sql` prints the database half of
//! the move and connects to nothing.
//!
//! ```text
//! cdn-reassign backup --objects DIR --backup DIR --map FILE
//! cdn-reassign apply  --objects DIR --backup DIR --map FILE [--only ID,ID] [--write]
//! cdn-reassign undo   --objects DIR --backup DIR --map FILE [--only ID,ID] [--write]
//! cdn-reassign sql    --backup DIR --map FILE [--only ID,ID] [--undo] [--commit]
//! ```
//!
//! A map line is `to_id<TAB>from_id<TAB>new_stem`; `#` and blank lines are
//! skipped. Both directories are flat: a card is `<ct_id>_<stem>.jpg` and
//! `<ct_id>_<stem>_homepage.webp`, and its new files are the same two under
//! `<to_id>_<new_stem>`. Sources are read from the backup only, never from the
//! objects directory: one card's source is another card's target. The backup also
//! says which name of a card is the present one, because after an apply the
//! objects directory holds both names.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Exit codes: ok, an error, wrong arguments.
pub const OK: u8 = 0;
pub const ERR: u8 = 1;
pub const USAGE: u8 = 2;

/// One file of a card. Both sides always carry the same stem, so a card's two
/// files travel together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Jpg,
    Webp,
}

const SIDES: [Side; 2] = [Side::Jpg, Side::Webp];

impl Side {
    fn suffix(self) -> &'static str {
        match self {
            Side::Jpg => ".jpg",
            Side::Webp => "_homepage.webp",
        }
    }
}

/// Flags that carry `=VALUE`, and the switches that stand alone.
const VALUES: [&str; 4] = ["objects", "backup", "map", "only"];
const SWITCHES: [&str; 3] = ["write", "undo", "commit"];

const TMP_PREFIX: &str = ".cdn-reassign-";

const HELP: &str = concat!(
    "usage: cdn-reassign backup --objects DIR --backup DIR --map FILE",
    " | cdn-reassign apply|undo --objects DIR --backup DIR --map FILE",
    " [--only ID,ID] [--write]",
    " | cdn-reassign sql --backup DIR --map FILE [--only ID,ID] [--undo] [--commit]"
);

/// One line on stderr, plus the exit code it deserves.
#[derive(Debug)]
pub struct AppError {
    pub code: u8,
    pub text: String,
}

impl AppError {
    fn err(text: String) -> Self {
        AppError { code: ERR, text }
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

fn bad<T>(text: String) -> Result<T, AppError> {
    Err(AppError::err(text))
}

fn refused<T>(text: String) -> Result<T, AppError> {
    Err(AppError { code: USAGE, text })
}

fn path_err<T>(path: &Path, detail: String) -> Result<T, AppError> {
    let name = path.display();
    bad(format!("{name}: {detail}"))
}

fn file_name_of(path: &Path) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => path.display().to_string(),
    }
}

// ---------------------------------------------------------------- flags

fn split_flag(text: &str, sep: char) -> Option<(&str, &str)> {
    text.split_once(sep)
}

fn arg_values<'a>(args: &'a [String], name: &str) -> Vec<&'a str> {
    let mut out: Vec<&'a str> = Vec::new();
    for arg in args {
        let rest = match arg.strip_prefix("--") {
            Some(rest) => rest,
            None => continue,
        };
        if let Some((key, value)) = split_flag(rest, '=') {
            if key == name {
                out.push(value);
            }
        }
    }
    out
}

/// A flag this command does not take, a `--flag` that wants `=VALUE`, a repeat,
/// an empty value and a stray argument are all wrong arguments (exit 2).
fn check_flags(command: &str, args: &[String]) -> Result<(), AppError> {
    for arg in args {
        if !arg.starts_with("--") {
            return refused(format!("unexpected argument {arg}"));
        }
        let rest = &arg[2..];
        if SWITCHES.contains(&rest) {
            if !allows(command, rest) {
                return refused(format!("{command} takes no --{rest}"));
            }
            continue;
        }
        let (key, value) = match split_flag(rest, '=') {
            Some(pair) => pair,
            None => return refused(format!("--{rest} needs =VALUE")),
        };
        if !VALUES.contains(&key) {
            return refused(format!("unknown argument --{key}"));
        }
        if !allows(command, key) {
            return refused(format!("{command} takes no --{key}"));
        }
        if value.is_empty() {
            return refused(format!("--{key} is empty"));
        }
        if arg_values(args, key).len() > 1 {
            return refused(format!("--{key} is given twice"));
        }
    }
    Ok(())
}

/// Which flags a command may be given. `sql` reads names from the backup and
/// writes no file, so it wants neither `--objects` nor `--write`.
fn allows(command: &str, key: &str) -> bool {
    match command {
        "backup" => matches!(key, "objects" | "backup" | "map"),
        "apply" | "undo" => matches!(key, "objects" | "backup" | "map" | "only" | "write"),
        _ => matches!(key, "backup" | "map" | "only" | "undo" | "commit"),
    }
}

fn arg_path(args: &[String], name: &str) -> Result<PathBuf, AppError> {
    match arg_values(args, name).as_slice() {
        [value] => Ok(PathBuf::from(*value)),
        _ => refused(format!("--{name} is required")),
    }
}

/// `--only=ID,ID,...`; every id must be a `to_id` of the map.
fn arg_ids(args: &[String], allowed: &BTreeSet<u64>) -> Result<Vec<u64>, AppError> {
    let value = match arg_values(args, "only").as_slice() {
        [] => return Ok(Vec::new()),
        [value] => *value,
        _ => return refused("--only is given twice".to_string()),
    };
    let mut ids: Vec<u64> = Vec::new();
    for item in value.split(',') {
        let id = match parse_id(item) {
            Some(id) => id,
            None => return refused(format!("--only: {item} is not a number")),
        };
        if !allowed.contains(&id) {
            return refused(format!("--only: id {id} is not a to_id of the map"));
        }
        if ids.contains(&id) {
            return refused(format!("--only: id {id} is given twice"));
        }
        ids.push(id);
    }
    if ids.is_empty() {
        return refused("--only is empty".to_string());
    }
    Ok(ids)
}

/// Was this switch given?
fn wants(args: &[String], name: &str) -> bool {
    let flag = format!("--{name}");
    args.iter().any(|arg| arg == &flag)
}

// ---------------------------------------------------------------- map

/// One line of the map: `to` takes the bytes stored under `from`, and gets them
/// a second time under `stem`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mapping {
    pub to: u64,
    pub from: u64,
    pub stem: String,
}

/// Digits only, so `7x` and `-3` are never ids.
pub fn parse_id(text: &str) -> Option<u64> {
    let text = text.trim();
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse::<u64>().ok()
}

/// A new stem is the tail of a card page name: lower case letters, digits and
/// hyphens, never empty.
fn stem_byte(byte: u8) -> bool {
    byte.is_ascii_digit() || byte.is_ascii_lowercase() || byte == b'-'
}

fn safe_stem(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(stem_byte)
}

/// `to_id<TAB>from_id<TAB>new_stem` per line. A line of nothing but white space
/// is blank, only a `\r` is taken off the end, and `#` lines are comments. A
/// repeated `to_id`, a `to_id` that is also its own `from_id`, a stem that is not
/// a page name, and an empty map are refused.
pub fn parse_map(text: &str) -> Result<Vec<Mapping>, String> {
    let mut map: Vec<Mapping> = Vec::new();
    let mut seen: HashMap<u64, usize> = HashMap::new();
    for (index, raw) in text.lines().enumerate() {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let at = index + 1;
        let parts: Vec<&str> = line.split('\t').collect();
        let (to, from, new) = match parts.as_slice() {
            [to, from, new] => (*to, *from, *new),
            _ => return Err(map_line(at, line, "is not to_id<TAB>from_id<TAB>new_stem")),
        };
        let to = match parse_id(to) {
            Some(to) => to,
            None => return Err(map_line(at, to, "is not digits")),
        };
        let from = match parse_id(from) {
            Some(from) => from,
            None => return Err(map_line(at, from, "is not digits")),
        };
        if to == from {
            return Err(map_line(at, &to.to_string(), "is also its from_id"));
        }
        if !safe_stem(new) {
            return Err(map_line(at, new, "is not a lower case hyphenated stem"));
        }
        if let Some(first) = seen.get(&to) {
            return Err(format!("map line {at}: to_id {to} repeats line {first}"));
        }
        seen.insert(to, at);
        map.push(Mapping {
            to,
            from,
            stem: new.to_string(),
        });
    }
    if map.is_empty() {
        return Err("map is empty".to_string());
    }
    Ok(map)
}

fn map_line(at: usize, item: &str, detail: &str) -> String {
    format!("map line {at}: {item} {detail}")
}

fn read_map(path: &Path) -> Result<Vec<Mapping>, AppError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) => return path_err(path, e.to_string()),
    };
    match parse_map(&text) {
        Ok(map) => Ok(map),
        Err(detail) => path_err(path, detail),
    }
}

/// The map a command was given, and the ids `--only` chose out of it.
pub struct Work {
    pub mappings: Vec<Mapping>,
    pub only: Vec<u64>,
}

fn read_work(map: &Path, flags: &[String]) -> Result<Work, AppError> {
    let mappings = read_map(map)?;
    let allowed: BTreeSet<u64> = mappings.iter().map(|m| m.to).collect();
    let only = arg_ids(flags, &allowed)?;
    Ok(Work { mappings, only })
}

// ---------------------------------------------------------------- names

/// The two names one stem gives a card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Names {
    pub jpg: String,
    pub webp: String,
}

impl Names {
    fn of(&self, side: Side) -> &str {
        match side {
            Side::Jpg => &self.jpg,
            Side::Webp => &self.webp,
        }
    }

    /// Both names of `id` under `stem`.
    fn full(id: u64, stem: &str) -> Names {
        Names {
            jpg: format!("{id}_{stem}.jpg"),
            webp: format!("{id}_{stem}_homepage.webp"),
        }
    }
}

/// One card: the names it has, the names the map gives it, and the card whose
/// bytes belong in all four files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub id: u64,
    pub present: Names,
    pub fresh: Option<Names>,
    pub source: Option<Box<Card>>,
}

impl Card {
    /// The file this card keeps its name on.
    fn dest(&self, dir: &Path, side: Side) -> PathBuf {
        dir.join(self.present.of(side))
    }

    /// The snapshot of that file: what the card held before any reassignment.
    fn backup_file(&self, backup: &Path, side: Side) -> PathBuf {
        backup.join(self.present.of(side))
    }
}

/// Every id of the map, both columns, sorted.
fn map_ids(mappings: &[Mapping]) -> Vec<u64> {
    let mut ids: Vec<u64> = Vec::new();
    for m in mappings {
        for id in [m.to, m.from] {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    ids.sort_unstable();
    ids
}

/// The names a directory holds, sorted, so a report never depends on the order
/// the directory was read in.
fn list_names(dir: &Path) -> Result<Vec<String>, String> {
    let mut names: Vec<String> = Vec::new();
    match fs::read_dir(dir) {
        Ok(entries) => {
            for entry in entries {
                match entry {
                    Ok(entry) => names.push(entry.file_name().to_string_lossy().into_owned()),
                    Err(e) => return Err(at(dir, &e.to_string())),
                }
            }
        }
        Err(e) => return Err(at(dir, &e.to_string())),
    }
    names.sort();
    Ok(names)
}

fn at(dir: &Path, detail: &str) -> String {
    format!("{}: {detail}", dir.display())
}

fn glob(names: &[String], prefix: &str, suffix: &str) -> Vec<String> {
    names
        .iter()
        .filter(|name| name.starts_with(prefix) && name.ends_with(suffix))
        .cloned()
        .collect()
}

fn stem(name: &str, side: Side) -> &str {
    name.strip_suffix(side.suffix()).unwrap_or(name)
}

/// The file is there, is no link, is a regular file and is not empty.
fn file_there(dir: &Path, name: &str) -> Result<(), String> {
    let path = dir.join(name);
    let meta = match fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(e) => return Err(at(&path, &e.to_string())),
    };
    if meta.file_type().is_symlink() {
        return Err(format!("{name} is a link"));
    }
    if !meta.is_file() {
        return Err(format!("{name} is not a regular file"));
    }
    if meta.len() == 0 {
        return Err(format!("{name} is empty"));
    }
    Ok(())
}

/// For every id, exactly one `<id>_*.jpg` and one `<id>_*_homepage.webp` in
/// `dir`, sharing a stem: the card's present names. Anything else is an error
/// naming the id.
pub fn find_pairs(dir: &Path, ids: &[u64]) -> Result<BTreeMap<u64, Names>, String> {
    let names = list_names(dir)?;
    let mut out: BTreeMap<u64, Names> = BTreeMap::new();
    for id in ids {
        let prefix = format!("{id}_");
        let jpg = one_name(&names, dir, *id, &prefix, Side::Jpg)?;
        let webp = one_name(&names, dir, *id, &prefix, Side::Webp)?;
        if stem(&jpg, Side::Jpg) != stem(&webp, Side::Webp) {
            return Err(format!("id {id}: {jpg} and {webp} do not share a stem"));
        }
        out.insert(*id, Names { jpg, webp });
    }
    Ok(out)
}

fn one_name(
    names: &[String],
    dir: &Path,
    id: u64,
    prefix: &str,
    side: Side,
) -> Result<String, String> {
    let suffix = side.suffix();
    let hits = glob(names, prefix, suffix);
    let here = dir.display();
    let name = match hits.as_slice() {
        [] => return Err(format!("id {id}: no {prefix}*{suffix} in {here}")),
        [one] => (*one).clone(),
        many => {
            let found = many.join(", ");
            let count = many.len();
            return Err(format!(
                "id {id}: found {count} files {prefix}*{suffix}: {found} in {here}"
            ));
        }
    };
    if let Err(e) = file_there(dir, &name) {
        return Err(format!("id {id}: {e}"));
    }
    Ok(name)
}

/// Give every card found in `present` the new names and the source its map line
/// gives it. A card the map only lends from keeps both empty. A new stem equal to
/// the present stem is refused, because it would rename nothing.
pub fn cards_of(present: &BTreeMap<u64, Names>, mappings: &[Mapping]) -> Result<Vec<Card>, String> {
    let mut fresh: HashMap<u64, Names> = HashMap::new();
    let mut froms: HashMap<u64, u64> = HashMap::new();
    for m in mappings {
        fresh.insert(m.to, Names::full(m.to, &m.stem));
        froms.insert(m.to, m.from);
    }
    let mut out: Vec<Card> = Vec::new();
    for (id, names) in present {
        if let Some(new) = fresh.get(id).filter(|new| new.jpg == names.jpg) {
            let at = &new.jpg;
            return Err(format!("id {id}: {at} is the name the card already has"));
        }
        let source = froms.get(id).and_then(|from| {
            present.get(from).map(|src| {
                Box::new(Card {
                    id: *from,
                    present: src.clone(),
                    fresh: None,
                    source: None,
                })
            })
        });
        out.push(Card {
            id: *id,
            present: names.clone(),
            fresh: fresh.get(id).cloned(),
            source,
        });
    }
    Ok(out)
}

/// The cards a command writes: every card the map renames, or only the chosen
/// ones. A card nobody chose, and one whose source is not on disk, is left out.
fn chosen_cards(cards: &[Card], only: &[u64]) -> Vec<Card> {
    cards
        .iter()
        .filter(|card| card.source.is_some())
        .filter(|card| only.is_empty() || only.contains(&card.id))
        .cloned()
        .collect()
}

/// The objects directory holds, for every card, its present pair and - when the
/// map renames the card - its new pair, which `apply` may not yet have written.
/// Nothing else may carry the id, and the present pair must be a real file there.
pub fn check_objects(cards: &[Card], objects: &Path) -> Result<(), String> {
    let names = list_names(objects)?;
    for card in cards {
        let id = card.id;
        let prefix = format!("{id}_");
        for side in SIDES {
            let keep = card.present.of(side);
            for hit in glob(&names, &prefix, side.suffix()) {
                let known = keep == hit
                    || card
                        .fresh
                        .as_ref()
                        .is_some_and(|fresh| fresh.of(side) == hit);
                if !known {
                    let there = objects.display();
                    let why = format!("id {id}: {hit} is no name of this card in {there}");
                    return Err(why);
                }
            }
            if let Err(e) = file_there(objects, keep) {
                return Err(format!("id {id}: {e}"));
            }
        }
    }
    Ok(())
}

/// The present names found in `dir`, with the new names and sources of the map.
/// `dir` is read for the present names alone, so a card without both of them
/// makes it incomplete; `role` names it, because the same call reads the backup
/// and the objects directory.
fn read_cards(
    dir: &Path,
    ids: &[u64],
    mappings: &[Mapping],
    role: &str,
) -> Result<Vec<Card>, AppError> {
    let present = match find_pairs(dir, ids) {
        Ok(present) => present,
        Err(detail) => return bad(format!("{role} is incomplete: {detail}")),
    };
    match cards_of(&present, mappings) {
        Ok(cards) => Ok(cards),
        Err(detail) => bad(detail),
    }
}

// ---------------------------------------------------------------- files

fn read_path(path: &Path) -> std::io::Result<Vec<u8>> {
    fs::read(path)
}

/// Create only, never replace, and sync: `backup` and the temp file.
fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn mode_of(path: &Path) -> std::io::Result<u32> {
    let meta = fs::metadata(path)?;
    Ok(meta.permissions().mode() & 0o7777)
}

/// Write `.cdn-reassign-<name>.tmp` beside the target, sync it, give it `mode`,
/// rename over it. The temp file is removed when any step fails.
fn replace_mode(path: &Path, bytes: &[u8], mode: u32) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let tail = format!("{TMP_PREFIX}{}.tmp", file_name_of(path));
    let tmp = dir.join(tail);
    let outcome = write_new(&tmp, bytes)
        .and_then(|()| fs::set_permissions(&tmp, fs::Permissions::from_mode(mode)))
        .and_then(|()| fs::rename(&tmp, path));
    if outcome.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    outcome
}

/// Replace a file, keeping the mode it has.
fn replace_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mode = mode_of(path).unwrap_or(0o644);
    replace_mode(path, bytes, mode)
}

// ---------------------------------------------------------------- backup

/// Snapshot the present file of every card into the backup directory under its
/// own name, creating it. The new-name files are never backed up: their bytes
/// come out of this snapshot. Never overwrites - the same bytes already there are
/// fine, other bytes are an error - and every copy is read back and compared.
pub fn run_backup(objects: &Path, backup: &Path, cards: &[Card]) -> Result<usize, AppError> {
    match fs::create_dir_all(backup) {
        Ok(()) => {}
        Err(e) => return path_err(backup, e.to_string()),
    }
    let mut copied = 0usize;
    for card in cards {
        for side in SIDES {
            let src = card.dest(objects, side);
            let bytes = match read_path(&src) {
                Ok(bytes) => bytes,
                Err(e) => return path_err(&src, e.to_string()),
            };
            let dst = card.backup_file(backup, side);
            if dst.exists() {
                let had = match read_path(&dst) {
                    Ok(had) => had,
                    Err(e) => return path_err(&dst, e.to_string()),
                };
                if had != bytes {
                    return path_err(&dst, "another picture is already backed up".to_string());
                }
                let there = dst.display();
                println!("kept\t{there}");
                continue;
            }
            if let Err(e) = write_new(&dst, &bytes) {
                return path_err(&dst, e.to_string());
            }
            let back = match read_path(&dst) {
                Ok(back) => back,
                Err(e) => return path_err(&dst, e.to_string()),
            };
            if back != bytes {
                return path_err(&dst, "the copy is not the bytes it read".to_string());
            }
            let there = dst.display();
            println!("copied\t{there}");
            copied += 1;
        }
    }
    Ok(copied)
}

// ---------------------------------------------------------------- apply / undo

/// What happens to one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// The card keeps this name: it gets the bytes it must hold.
    Keep,
    /// A new-name file, which `apply` writes.
    Fresh,
    /// A new-name file, which `undo` takes away.
    Drop,
}

/// One file a command changes. A file is reported by name, because the name is
/// the key a card points at.
#[derive(Debug)]
struct Job {
    kind: Kind,
    key: String,
    source_key: String,
    dest: PathBuf,
    /// The bytes the file must hold afterwards; empty for a removal.
    bytes: Vec<u8>,
    /// The snapshot of the present name.
    own: PathBuf,
    /// The snapshot whose bytes the present name may hold instead of `bytes`,
    /// which is the other direction of the move.
    alt: PathBuf,
    /// The file whose mode a new-name file copies.
    from_mode: PathBuf,
    verb: &'static str,
    tsize: u64,
}

impl Job {
    /// Dry-run line: what will happen, to which name, from which, and both sizes.
    fn plan_line(&self) -> String {
        let size = self.bytes.len();
        let (verb, key, src, old) = (self.verb, &self.key, &self.source_key, self.tsize);
        format!("{verb}\t{key}\t{src}\t{old}\t{size}")
    }
}

/// A job that changes something when it runs.
fn worth_doing(job: &Job) -> bool {
    matches!(job.verb, "would replace" | "would create" | "would remove")
}

/// Check the whole plan before anything is written. The backup must be complete.
/// The present name may hold only its own snapshot or the bytes the map sends it,
/// which are the two states it can be in; a new-name file must be absent or hold
/// exactly the bytes `apply` writes. Anything else stops the command. `back` is
/// the undo direction, where a card goes back to its own bytes and loses the new
/// names, which are still checked against what `apply` had written into them.
fn plan_jobs(
    cards: &[Card],
    objects: &Path,
    backup: &Path,
    back: bool,
) -> Result<Vec<Job>, AppError> {
    let mut jobs: Vec<Job> = Vec::new();
    for card in cards {
        let (fresh, source) = match (&card.fresh, &card.source) {
            (Some(fresh), Some(source)) => (fresh.clone(), source.clone()),
            _ => continue,
        };
        for side in SIDES {
            let own = card.backup_file(backup, side);
            let from = backup.join(source.present.of(side));
            let kept = match read_path(&own) {
                Ok(kept) => kept,
                Err(e) => return path_err(&own, format!("the backup is incomplete: {e}")),
            };
            let wrote = match read_path(&from) {
                Ok(wrote) => wrote,
                Err(e) => return path_err(&from, format!("the backup is incomplete: {e}")),
            };
            let here = card.dest(objects, side);
            let held = match read_path(&here) {
                Ok(held) => held,
                Err(e) => return path_err(&here, e.to_string()),
            };
            if held != kept && held != wrote {
                return path_err(
                    &here,
                    "it holds neither its own backup nor the new bytes".to_string(),
                );
            }
            let want = if back { &own } else { &from };
            let alt = if back { &from } else { &own };
            let bytes = if back { &kept } else { &wrote };
            let verb = if held == *bytes {
                "same"
            } else {
                "would replace"
            };
            jobs.push(Job {
                kind: Kind::Keep,
                key: file_name_of(&here),
                source_key: file_name_of(want),
                dest: here.clone(),
                bytes: bytes.clone(),
                own: own.clone(),
                alt: alt.clone(),
                from_mode: here.clone(),
                verb,
                tsize: held.len() as u64,
            });
            let there = objects.join(fresh.of(side));
            let have = read_path(&there);
            let (made, size) = match have.as_deref() {
                Ok(have) => {
                    if have != wrote.as_slice() {
                        let why = "it holds a picture the map does not send here";
                        return path_err(&there, why.to_string());
                    }
                    (true, have.len() as u64)
                }
                Err(e) => {
                    if e.kind() != ErrorKind::NotFound {
                        return path_err(&there, e.to_string());
                    }
                    (false, 0)
                }
            };
            let verb = match (made, back) {
                (true, true) => "would remove",
                (true, false) => "same",
                (false, true) => "gone",
                (false, false) => "would create",
            };
            jobs.push(Job {
                kind: if back { Kind::Drop } else { Kind::Fresh },
                key: file_name_of(&there),
                source_key: file_name_of(&from),
                dest: there,
                bytes: if back { Vec::new() } else { wrote.clone() },
                own,
                alt: from,
                from_mode: here,
                verb,
                tsize: size,
            });
        }
    }
    Ok(jobs)
}

/// Report the plan; with `write`, do it. A file that comes out wrong goes back to
/// what it held, or away when it was new, and the command stops.
fn run_writes(jobs: &[Job], write: bool) -> Result<(), AppError> {
    for job in jobs {
        if !worth_doing(job) || !write {
            let line = job.plan_line();
            println!("{line}");
            continue;
        }
        match job.kind {
            Kind::Drop => remove_job(job)?,
            Kind::Fresh => create_job(job)?,
            Kind::Keep => keep_job(job)?,
        }
    }
    Ok(())
}

/// Take away a new-name file, whose bytes the plan already checked.
fn remove_job(job: &Job) -> Result<(), AppError> {
    if let Err(e) = fs::remove_file(&job.dest) {
        return path_err(&job.dest, e.to_string());
    }
    let key = &job.key;
    println!("removed\t{key}");
    Ok(())
}

/// Write a new-name file. It is absent, or already holds these exact bytes; it
/// takes the mode of the file this card keeps its name on.
fn create_job(job: &Job) -> Result<(), AppError> {
    if let Ok(have) = read_path(&job.dest) {
        if have != job.bytes {
            return path_err(&job.dest, "it holds another picture now".to_string());
        }
    }
    let mode = match mode_of(&job.from_mode) {
        Ok(mode) => mode,
        Err(e) => return path_err(&job.from_mode, e.to_string()),
    };
    write_job(job, Some(mode), None)
}

/// Replace a file the card keeps its name on. Only the two pictures the plan
/// found it able to hold may be there, so both snapshots are read again.
fn keep_job(job: &Job) -> Result<(), AppError> {
    let before = match read_path(&job.dest) {
        Ok(before) => before,
        Err(e) => return path_err(&job.dest, e.to_string()),
    };
    if before != job.bytes && !one_of(&job.own, &job.alt, &before)? {
        return path_err(&job.dest, "another picture is there now".to_string());
    }
    write_job(job, None, Some(&before))
}

/// Does one of the two snapshots hold these bytes?
fn one_of(one: &Path, two: &Path, before: &[u8]) -> Result<bool, AppError> {
    for path in [one, two] {
        let had = match read_path(path) {
            Ok(had) => had,
            Err(e) => return path_err(path, e.to_string()),
        };
        if had == before {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Write, then read back and compare. `mode` is the mode of the present-name file
/// for a new name, and the file's own mode otherwise; `was` is what a file that
/// comes out wrong is put back to.
fn write_job(job: &Job, mode: Option<u32>, was: Option<&[u8]>) -> Result<(), AppError> {
    let made = match mode {
        Some(mode) => replace_mode(&job.dest, &job.bytes, mode),
        None => replace_file(&job.dest, &job.bytes),
    };
    if let Err(e) = made {
        return path_err(&job.dest, e.to_string());
    }
    let after = match read_path(&job.dest) {
        Ok(after) => after,
        Err(e) => return path_err(&job.dest, e.to_string()),
    };
    if after != job.bytes {
        match was {
            Some(old) => restore(&job.dest, old)?,
            None => {
                let _ = fs::remove_file(&job.dest);
            }
        }
        return path_err(&job.dest, "the read-back differs".to_string());
    }
    let size = job.bytes.len();
    let key = &job.key;
    println!("wrote\t{key}\t{size}");
    Ok(())
}

/// Put back what a target held before a write that came out wrong.
fn restore(path: &Path, bytes: &[u8]) -> Result<(), AppError> {
    let _ = fs::remove_file(path);
    match write_new(path, bytes) {
        Ok(()) => Ok(()),
        Err(e) => path_err(path, format!("and it could not be put back: {e}")),
    }
}

/// The last line of a run: how many files this step touched.
fn report(name: &str, write: bool, jobs: &[Job]) {
    let done: Vec<&Job> = jobs.iter().filter(|job| worth_doing(job)).collect();
    let bytes = done.iter().map(|job| job.bytes.len()).sum::<usize>();
    let word = if write { "wrote" } else { "would write" };
    let count = done.len();
    let line = format!("{name} {word} {count} files {bytes} bytes");
    println!("{line}");
}

// ---------------------------------------------------------------- sql

const CDN: &str = "https://cdn.pokoin.com/";

/// One column of one table, and which part of the card address it holds.
#[derive(Debug, Clone, Copy)]
struct Column {
    name: &'static str,
    field: Field,
}

/// Which of the four names of a card a column is built from.
#[derive(Debug, Clone, Copy)]
enum Field {
    JpgUrl,
    WebpUrl,
    JpgKey,
    WebpKey,
}

impl Field {
    /// The temporary table column with the value the update leaves...
    fn left_column(self) -> &'static str {
        match self {
            Field::JpgUrl => "old_jpg",
            Field::WebpUrl => "old_webp",
            Field::JpgKey => "old_jpg_key",
            Field::WebpKey => "old_webp_key",
        }
    }

    /// ... and the one with the value it puts there.
    fn set_column(self) -> &'static str {
        match self {
            Field::JpgUrl => "new_jpg",
            Field::WebpUrl => "new_webp",
            Field::JpgKey => "new_jpg_key",
            Field::WebpKey => "new_webp_key",
        }
    }
}

/// One of the four tables a leftover picture is named in.
struct Table {
    name: &'static str,
    /// The column that holds the leftover ct_id.
    key: &'static str,
    columns: &'static [Column],
    /// An extra SET clause, comma-led.
    more: &'static str,
    /// Fields a trigger may move on its own.
    allow: &'static [&'static str],
}

const JPG_COLUMNS: [Column; 3] = [
    Column {
        name: "image_url",
        field: Field::JpgUrl,
    },
    Column {
        name: "cdn_image_url",
        field: Field::JpgUrl,
    },
    Column {
        name: "preview_image_url",
        field: Field::JpgUrl,
    },
];

const CANDIDATE_COLUMNS: [Column; 4] = [
    Column {
        name: "image_url",
        field: Field::JpgUrl,
    },
    Column {
        name: "cdn_image_url",
        field: Field::JpgUrl,
    },
    Column {
        name: "preview_image_url",
        field: Field::JpgUrl,
    },
    Column {
        name: "homepage_image_url",
        field: Field::WebpUrl,
    },
];

const BLUEPRINT_COLUMNS: [Column; 4] = [
    Column {
        name: "cdn_image_url",
        field: Field::JpgUrl,
    },
    Column {
        name: "cdn_object_key",
        field: Field::JpgKey,
    },
    Column {
        name: "homepage_image_url",
        field: Field::WebpUrl,
    },
    Column {
        name: "homepage_object_key",
        field: Field::WebpKey,
    },
];

const TABLES: [Table; 4] = [
    Table {
        name: "marketplace_cards",
        key: "ct_id",
        columns: &JPG_COLUMNS,
        more: "",
        allow: &[],
    },
    Table {
        name: "marketplace_card_versions",
        key: "ct_id",
        columns: &JPG_COLUMNS,
        more: "",
        allow: &[],
    },
    Table {
        name: "marketplace_search_candidates",
        key: "ct_id",
        columns: &CANDIDATE_COLUMNS,
        more: ",\n         projected_at = now()",
        allow: &["projected_at", "artwork_cluster_sort"],
    },
    Table {
        name: "pokoin_pokemon_blueprints",
        key: "id",
        columns: &BLUEPRINT_COLUMNS,
        more: "",
        allow: &[],
    },
];

const SQL_BEGIN: &str = concat!(
    "\\set ON_ERROR_STOP on\n",
    "BEGIN;\n",
    "SET LOCAL lock_timeout = '10s';\n",
    "\n",
);

const SQL_CARDS: &str = concat!(
    "CREATE TEMP TABLE reassign_cards (\n",
    "  ct_id bigint NOT NULL,\n",
    "  old_jpg text NOT NULL,\n",
    "  new_jpg text NOT NULL,\n",
    "  old_webp text NOT NULL,\n",
    "  new_webp text NOT NULL,\n",
    "  old_jpg_key text NOT NULL,\n",
    "  new_jpg_key text NOT NULL,\n",
    "  old_webp_key text NOT NULL,\n",
    "  new_webp_key text NOT NULL\n",
    ") ON COMMIT DROP;\n",
    "\n",
    "INSERT INTO reassign_cards\n",
    "  (ct_id, old_jpg, new_jpg, old_webp, new_webp,\n",
    "   old_jpg_key, new_jpg_key, old_webp_key, new_webp_key)\n",
    "VALUES\n",
);

const SQL_REPORT: &str = concat!(
    "SELECT c.ct_id, s.name, s.cdn_image_url\n",
    "  FROM reassign_cards c\n",
    "  JOIN public.marketplace_search_candidates s ON s.ct_id::text = c.ct_id::text\n",
    " ORDER BY c.ct_id;\n",
    "\n",
);

/// A name may only carry characters that cannot end a SQL string or change a
/// URL: digits, lower case letters and `-`, `_`, `.`. Anything else stops `sql`.
fn safe_byte(byte: u8) -> bool {
    byte.is_ascii_digit() || byte.is_ascii_lowercase() || matches!(byte, b'-' | b'_' | b'.')
}

fn safe_name(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(safe_byte)
}

/// A card address, as a SQL string literal.
fn url(name: &str) -> String {
    let cdn = CDN;
    let full = format!("{cdn}{name}");
    format!("'{full}'")
}

fn quoted(name: &str) -> String {
    format!("'{name}'")
}

/// The four addresses and the four keys of one card, the value it leaves first.
/// `back` is the undo direction, where the present name is the one being left.
fn sql_row(card: &Card, back: bool) -> Option<String> {
    let fresh = card.fresh.as_ref()?;
    let (old, new) = if back {
        (fresh, &card.present)
    } else {
        (&card.present, fresh)
    };
    let values: [String; 8] = [
        url(old.of(Side::Jpg)),
        url(new.of(Side::Jpg)),
        url(old.of(Side::Webp)),
        url(new.of(Side::Webp)),
        quoted(old.of(Side::Jpg)),
        quoted(new.of(Side::Jpg)),
        quoted(old.of(Side::Webp)),
        quoted(new.of(Side::Webp)),
    ];
    let id = card.id;
    let joined = values.join(", ");
    Some(format!("  ({id}, {joined})"))
}

/// The SET clause: every column named once, plus the clause this table needs.
fn set_list(table: &Table) -> String {
    let mut parts: Vec<String> = Vec::new();
    for column in table.columns {
        parts.push(format!("{} = c.{}", column.name, column.field.set_column()));
    }
    let joined = parts.join(",\n         ");
    let mut out = format!("     SET {joined}");
    if !table.more.is_empty() {
        out.push_str(table.more);
    }
    out.push('\n');
    out
}

/// The WHERE clause: the id matches, and every column still holds the value the
/// update is about to replace.
fn where_list(table: &Table) -> String {
    let mut parts: Vec<String> = Vec::new();
    for column in table.columns {
        parts.push(format!(
            "t.{} = c.{}",
            column.name,
            column.field.left_column()
        ));
    }
    let joined = parts.join("\n     AND ");
    let id = table.key;
    format!("   WHERE t.{id}::text = c.ct_id::text\n     AND {joined};\n")
}

/// The fields this update may move, as the array the jsonb guard strips off.
fn field_list(table: &Table) -> String {
    let mut parts: Vec<String> = Vec::new();
    for column in table.columns {
        parts.push(quoted(column.name));
    }
    for name in table.allow {
        parts.push(quoted(name));
    }
    let joined = parts.join(", ");
    format!("ARRAY[{joined}]")
}

/// The three pieces one table gets: the row snapshot, the single UPDATE with its
/// row count, and the guard that no other field of the row moved.
fn table_block(table: &Table) -> String {
    let name = table.name;
    let id = table.key;
    let fields = field_list(table);
    let mut out = String::new();
    let snap = format!("CREATE TEMP TABLE before_{name} ON COMMIT DROP AS\n");
    out.push_str(&snap);
    out.push_str("SELECT c.ct_id, to_jsonb(t) AS kept\n");
    out.push_str("  FROM reassign_cards c\n");
    let join = format!("  JOIN public.{name} t ON t.{id}::text = c.ct_id::text;\n\n");
    out.push_str(&join);
    out.push_str("DO $$\nDECLARE\n  want integer;\n  done integer;\nBEGIN\n");
    out.push_str("  SELECT count(*) INTO want FROM reassign_cards;\n");
    let update = format!("  UPDATE public.{name} AS t\n");
    out.push_str(&update);
    out.push_str(&set_list(table));
    out.push_str("    FROM reassign_cards AS c\n");
    out.push_str(&where_list(table));
    out.push_str("  GET DIAGNOSTICS done = ROW_COUNT;\n");
    out.push_str("  IF done <> want THEN\n");
    let shout = format!("    RAISE EXCEPTION '{name}: rows changed % instead of %', done, want;\n");
    out.push_str(&shout);
    out.push_str("  END IF;\nEND\n$$;\n\n");
    out.push_str("DO $$\nDECLARE\n  moved integer;\nBEGIN\n");
    out.push_str("  SELECT count(*) INTO moved\n");
    let kept = format!("    FROM before_{name} b\n");
    out.push_str(&kept);
    let again = format!("    JOIN public.{name} t ON t.{id}::text = b.ct_id::text\n");
    out.push_str(&again);
    let diff = format!("   WHERE b.kept - {fields} IS DISTINCT FROM to_jsonb(t) - {fields};\n");
    out.push_str(&diff);
    out.push_str("  IF moved > 0 THEN\n");
    let other = format!("    RAISE EXCEPTION '{name}: rows changed another field: %', moved;\n");
    out.push_str(&other);
    out.push_str("  END IF;\nEND\n$$;\n\n");
    out
}

/// One transaction, printed for `psql -f` and connecting to nothing: the cards,
/// the four updates with their row counts, the guard that no other field moved,
/// the rows each card will point at, and a rollback unless `commit` was given.
pub fn sql_text(
    cards: &[Card],
    only: &[u64],
    back: bool,
    commit: bool,
) -> Result<String, AppError> {
    let chosen = chosen_cards(cards, only);
    let mut names: Vec<&str> = Vec::new();
    for card in &chosen {
        for side in SIDES {
            names.push(card.present.of(side));
            if let Some(fresh) = &card.fresh {
                names.push(fresh.of(side));
            }
        }
    }
    let wrong = names.iter().find(|name| !safe_name(name));
    if let Some(name) = wrong {
        let why = "a name of anything but digits, lower case letters, hyphen, \
                   underscore and dot cannot go into SQL";
        return bad(format!("{name}: {why}"));
    }
    let rows: Vec<String> = chosen
        .iter()
        .filter_map(|card| sql_row(card, back))
        .collect();
    let word = if back {
        "new name back to the present one"
    } else {
        "present name to the new one"
    };
    let count = rows.len();
    let mut out = String::new();
    let head = format!("-- cdn-reassign sql: {count} cards, {word}.\n");
    out.push_str(&head);
    out.push_str(SQL_BEGIN);
    out.push_str(SQL_CARDS);
    out.push_str(&rows.join(",\n"));
    out.push_str(";\n\n");
    for table in &TABLES {
        out.push_str(&table_block(table));
    }
    out.push_str(SQL_REPORT);
    let end = if commit { "COMMIT;\n" } else { "ROLLBACK;\n" };
    out.push_str(end);
    Ok(out)
}

/// Print the script of `sql` to stdout. The present names come from the backup,
/// which is the only directory that holds nothing but them.
fn print_sql(backup: &Path, work: &Work, back: bool, commit: bool) -> Result<(), AppError> {
    let ids = map_ids(&work.mappings);
    let cards = read_cards(backup, &ids, &work.mappings, "the backup")?;
    let text = sql_text(&cards, &work.only, back, commit)?;
    print!("{text}");
    Ok(())
}

// ---------------------------------------------------------------- run

/// One command, exactly as `main` runs it.
pub fn run(args: &[String]) -> Result<(), AppError> {
    let name = match args.first().map(String::as_str) {
        Some(name @ ("backup" | "apply" | "undo" | "sql")) => name,
        Some(other) => return refused(format!("unknown command {other}")),
        None => return refused(HELP.to_string()),
    };
    let (flags, positional) = split_flags(&args[1..]);
    check_flags(name, &flags)?;
    if let Some(extra) = positional.first() {
        return refused(format!("unexpected argument {extra}"));
    }
    let backup = arg_path(&flags, "backup")?;
    let map = arg_path(&flags, "map")?;
    let work = read_work(&map, &flags)?;
    let missing_backup = !backup.exists();
    let no_parent = backup.parent().is_some_and(|parent| !parent.exists());
    if missing_backup && name != "backup" {
        return path_err(&backup, "no such directory; run backup first".to_string());
    }
    if missing_backup && no_parent {
        return path_err(&backup, "its parent does not exist".to_string());
    }
    if name == "sql" {
        let back = wants(&flags, "undo");
        let commit = wants(&flags, "commit");
        return print_sql(&backup, &work, back, commit);
    }
    let objects = arg_path(&flags, "objects")?;
    if !objects.is_dir() {
        return path_err(&objects, "no such directory".to_string());
    }
    // The present names come from the backup once it exists: after an apply the
    // objects directory holds the new names beside them. Every id of the map is
    // looked for, so a card that only lends a picture is checked too.
    let ids = map_ids(&work.mappings);
    let (stems, role) = if missing_backup {
        (&objects, "the objects directory")
    } else {
        (&backup, "the backup")
    };
    let cards = read_cards(stems, &ids, &work.mappings, role)?;
    if let Err(detail) = check_objects(&cards, &objects) {
        return bad(detail);
    }
    if name == "backup" {
        let count = run_backup(&objects, &backup, &cards)?;
        println!("backup files {count}");
        return Ok(());
    }
    let chosen = chosen_cards(&cards, &work.only);
    let jobs = plan_jobs(&chosen, &objects, &backup, name == "undo")?;
    let write = wants(&flags, "write");
    run_writes(&jobs, write)?;
    report(name, write, &jobs);
    Ok(())
}

fn split_flags(args: &[String]) -> (Vec<String>, Vec<String>) {
    let mut flags: Vec<String> = Vec::new();
    let mut positional: Vec<String> = Vec::new();
    for arg in args {
        if arg.starts_with("--") {
            flags.push(arg.clone());
        } else {
            positional.push(arg.clone());
        }
    }
    (flags, positional)
}

/// The command line of `main`: one error line on stderr, exit 0, 1 or 2.
pub fn run_and_exit(args: &[String]) -> ExitCode {
    match run(args) {
        Ok(()) => ExitCode::from(OK),
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(e.code)
        }
    }
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    fn put(at: &Path, bytes: &[u8]) {
        fs::write(at, bytes).unwrap();
    }

    fn rm(at: &Path) {
        fs::remove_file(at).unwrap();
    }

    fn mkdir(at: &Path) {
        fs::create_dir(at).unwrap();
    }

    fn mkdir_all(at: &Path) {
        fs::create_dir_all(at).unwrap();
    }

    fn link(from: &Path, to: &Path) {
        std::os::unix::fs::symlink(from, to).unwrap();
    }

    fn perm(at: &Path) -> u32 {
        let mode = fs::metadata(at).unwrap().permissions().mode();
        mode & 0o7777
    }

    fn files(root: &Path) -> usize {
        fs::read_dir(root).unwrap().count()
    }

    /// Both keys of a card, loose in the directory that is read.
    fn flat_key(root: &Path, id: u64, tail: &str, jpg: &[u8], webp: &[u8]) {
        put(&root.join(format!("{id}{tail}.jpg")), jpg);
        put(&root.join(format!("{id}{tail}_homepage.webp")), webp);
    }

    fn scratch(name: &str) -> PathBuf {
        let tail = format!("cdn-reassign-unit-{name}");
        let at = std::env::temp_dir().join(tail);
        let _ = fs::remove_dir_all(&at);
        mkdir_all(&at);
        at
    }

    fn clean(at: &Path) {
        let _ = fs::remove_dir_all(at);
    }

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    fn line(to: u64, from: u64, stem: &str) -> Mapping {
        Mapping {
            to,
            from,
            stem: stem.to_string(),
        }
    }

    /// The two keys of card `id` under the stem `tail`.
    fn names(id: u64, tail: &str) -> Names {
        Names {
            jpg: format!("{id}_{tail}.jpg"),
            webp: format!("{id}_{tail}_homepage.webp"),
        }
    }

    /// Card 7 with its present names, the new ones of the map and 8 as source.
    fn card_seven(tail: &str) -> Card {
        Card {
            id: 7,
            present: names(7, tail),
            fresh: Some(names(7, "new")),
            source: Some(Box::new(Card {
                id: 8,
                present: names(8, "b"),
                fresh: None,
                source: None,
            })),
        }
    }

    #[test]
    fn ids_are_digits_only() {
        assert_eq!(parse_id("419111"), Some(419111));
        assert_eq!(parse_id(" 12 "), Some(12));
        assert_eq!(parse_id(""), None);
        assert_eq!(parse_id("12a"), None);
        assert_eq!(parse_id("-3"), None);
    }

    #[test]
    fn map_wants_three_columns_and_a_plain_stem() {
        let one = parse_map("7\t8\tnew-seven\n").unwrap();
        assert_eq!(one, vec![line(7, 8, "new-seven")]);
        assert!(parse_map("").is_err());
        assert!(parse_map("# only a comment\n").is_err());
        assert!(parse_map("7\t8\n").is_err());
        assert!(parse_map("7\t8\tnew\textra\n").is_err());
        assert!(parse_map("7 8 new\n").is_err());
        assert!(parse_map("7\t8\tnew_seven\n").is_err());
        assert!(parse_map("7\t8\tNew-Seven\n").is_err());
        assert!(parse_map("7\t8\t\n").is_err());
        assert!(parse_map("7\t8x\tnew\n").is_err());
        assert!(parse_map("7\t8\tnew\n7\t9\told\n").is_err());
        assert!(parse_map("7\t7\tnew\n").is_err());
    }

    #[test]
    fn map_skips_blanks_and_comments() {
        let want = vec![line(7, 8, "a"), line(9, 10, "b")];
        let text = "# what\n\n7\t8\ta\n\n9\t10\tb\n";
        assert_eq!(parse_map(text), Ok(want.clone()));
        assert_eq!(map_ids(&want), vec![7, 8, 9, 10]);
    }

    #[test]
    fn cards_carry_present_and_new_names() {
        let mut present: BTreeMap<u64, Names> = BTreeMap::new();
        present.insert(7, names(7, "a"));
        present.insert(8, names(8, "b"));
        let map = vec![line(7, 8, "new-seven")];
        let cards = cards_of(&present, &map).unwrap();
        assert_eq!(cards.len(), 2);
        let seven = &cards[0];
        let fresh = seven.fresh.as_ref().unwrap();
        assert_eq!(fresh.jpg, "7_new-seven.jpg");
        assert_eq!(fresh.webp, "7_new-seven_homepage.webp");
        assert_eq!(seven.source.as_ref().unwrap().id, 8);
        assert_eq!(cards[1].fresh, None);
        assert_eq!(cards[1].source, None);
    }

    #[test]
    fn a_new_stem_equal_to_the_present_stem_is_refused() {
        let mut present: BTreeMap<u64, Names> = BTreeMap::new();
        present.insert(7, names(7, "a"));
        present.insert(8, names(8, "b"));
        let why = cards_of(&present, &[line(7, 8, "a")]).unwrap_err();
        assert!(why.contains("already has"), "{why}");
    }

    #[test]
    fn chosen_cards_are_the_ones_the_map_renames() {
        let mut present: BTreeMap<u64, Names> = BTreeMap::new();
        present.insert(7, names(7, "a"));
        present.insert(8, names(8, "b"));
        present.insert(9, names(9, "c"));
        let map = vec![line(7, 8, "x"), line(9, 8, "y")];
        let cards = cards_of(&present, &map).unwrap();
        let all: Vec<u64> = chosen_cards(&cards, &[]).iter().map(|c| c.id).collect();
        assert_eq!(all, vec![7, 9]);
        let one: Vec<u64> = chosen_cards(&cards, &[9]).iter().map(|c| c.id).collect();
        assert_eq!(one, vec![9]);
    }

    #[test]
    fn a_card_needs_one_key_of_each_suffix() {
        let dir = scratch("pairs");
        flat_key(&dir, 7, "_a", b"jpg", b"webp");
        assert!(find_pairs(&dir, &[7]).is_ok());
        rm(&dir.join("7_a_homepage.webp"));
        let hole = find_pairs(&dir, &[7]).unwrap_err();
        assert!(hole.contains("homepage.webp"));
        clean(&dir);

        let two = scratch("pairs-two");
        flat_key(&two, 7, "_a", b"jpg", b"webp");
        put(&two.join("7_c.jpg"), b"jpg");
        assert!(find_pairs(&two, &[7]).unwrap_err().contains("2 files"));
        clean(&two);

        let other = scratch("pairs-stem");
        put(&other.join("7_a.jpg"), b"jpg");
        put(&other.join("7_b_homepage.webp"), b"webp");
        assert!(find_pairs(&other, &[7]).unwrap_err().contains("stem"));
        clean(&other);

        let none = scratch("pairs-none");
        assert!(find_pairs(&none, &[7]).unwrap_err().contains("id 7"));
        clean(&none);
    }

    #[test]
    fn a_card_key_is_a_regular_file_with_bytes() {
        let dir = scratch("pairs-bad");
        flat_key(&dir, 7, "_a", b"jpg", b"webp");
        link(&dir.join("7_a.jpg"), &dir.join("8_a.jpg"));
        put(&dir.join("8_a_homepage.webp"), b"webp");
        assert!(find_pairs(&dir, &[8]).unwrap_err().contains("link"));
        rm(&dir.join("8_a.jpg"));
        put(&dir.join("8_a.jpg"), b"jpg");
        assert!(find_pairs(&dir, &[8]).is_ok());
        mkdir(&dir.join("9_a.jpg"));
        put(&dir.join("9_a_homepage.webp"), b"webp");
        assert!(find_pairs(&dir, &[9]).unwrap_err().contains("regular"));
        let _ = fs::remove_dir_all(dir.join("9_a.jpg"));
        put(&dir.join("9_a.jpg"), b"");
        assert!(find_pairs(&dir, &[9]).unwrap_err().contains("empty"));
        clean(&dir);
    }

    #[test]
    fn objects_holds_the_present_and_the_new_name_only() {
        let dir = scratch("objects-check");
        let cards = vec![card_seven("a")];
        flat_key(&dir, 7, "_a", b"jpg", b"webp");
        assert!(check_objects(&cards, &dir).is_ok());
        put(&dir.join("7_new.jpg"), b"jpg");
        put(&dir.join("7_new_homepage.webp"), b"webp");
        assert!(check_objects(&cards, &dir).is_ok());
        put(&dir.join("7_other.jpg"), b"jpg");
        let why = check_objects(&cards, &dir).unwrap_err();
        assert!(why.contains("7_other.jpg"), "{why}");
        rm(&dir.join("7_other.jpg"));
        rm(&dir.join("7_a_homepage.webp"));
        assert!(check_objects(&cards, &dir).unwrap_err().contains("id 7"));
        clean(&dir);
    }

    /// The verbs of a plan, in the order the files are reported.
    fn verbs(jobs: &[Job]) -> Vec<&'static str> {
        jobs.iter().map(|job| job.verb).collect()
    }

    /// Card 7, its own snapshot and the picture of 8 it is fed from.
    fn backup_pair(backup: &Path) {
        put(&backup.join("7_a.jpg"), b"own");
        put(&backup.join("7_a_homepage.webp"), b"ownw");
        put(&backup.join("8_b.jpg"), b"src");
        put(&backup.join("8_b_homepage.webp"), b"srcw");
    }

    #[test]
    fn a_plan_writes_both_names_and_undoes_the_same_files() {
        let objects = scratch("plan-objects");
        let backup = scratch("plan-backup");
        backup_pair(&backup);
        put(&objects.join("7_a.jpg"), b"own");
        put(&objects.join("7_a_homepage.webp"), b"ownw");
        let cards = vec![card_seven("a")];
        let jobs = plan_jobs(&cards, &objects, &backup, false).unwrap();
        let keys: Vec<&str> = jobs.iter().map(|job| job.key.as_str()).collect();
        assert_eq!(keys.len(), 4);
        assert_eq!(keys[0], "7_a.jpg");
        assert_eq!(keys[1], "7_new.jpg");
        assert_eq!(keys[2], "7_a_homepage.webp");
        assert_eq!(keys[3], "7_new_homepage.webp");
        assert_eq!(
            verbs(&jobs),
            vec![
                "would replace",
                "would create",
                "would replace",
                "would create"
            ]
        );
        run_writes(&jobs, true).unwrap();
        assert_eq!(fs::read(objects.join("7_a.jpg")).unwrap(), b"src");
        let tile = objects.join("7_new_homepage.webp");
        assert_eq!(fs::read(tile).unwrap(), b"srcw");
        let back = plan_jobs(&cards, &objects, &backup, true).unwrap();
        assert_eq!(
            verbs(&back),
            vec![
                "would replace",
                "would remove",
                "would replace",
                "would remove"
            ]
        );
        run_writes(&back, true).unwrap();
        assert_eq!(fs::read(objects.join("7_a.jpg")).unwrap(), b"own");
        assert!(!objects.join("7_new.jpg").exists());
        assert!(!objects.join("7_new_homepage.webp").exists());
        clean(&objects);
        clean(&backup);
    }

    #[test]
    fn a_plan_refuses_a_file_it_cannot_explain() {
        let objects = scratch("plan-stray");
        let backup = scratch("plan-stray-backup");
        backup_pair(&backup);
        put(&objects.join("7_a.jpg"), b"own");
        put(&objects.join("7_a_homepage.webp"), b"ownw");
        let cards = vec![card_seven("a")];
        put(&objects.join("7_a.jpg"), b"third");
        let wrong = plan_jobs(&cards, &objects, &backup, false);
        let why = wrong.unwrap_err().text;
        assert!(why.contains("neither its own"), "{why}");
        put(&objects.join("7_a.jpg"), b"own");
        put(&objects.join("7_new.jpg"), b"foreign");
        let wrong = plan_jobs(&cards, &objects, &backup, false);
        let why = wrong.unwrap_err().text;
        assert!(why.contains("does not send here"), "{why}");
        rm(&objects.join("7_new.jpg"));
        // Applied, and then someone changed the new-name file under it.
        put(&objects.join("7_a.jpg"), b"src");
        put(&objects.join("7_new.jpg"), b"src");
        put(&objects.join("7_new_homepage.webp"), b"other");
        let wrong = plan_jobs(&cards, &objects, &backup, true);
        let why = wrong.unwrap_err().text;
        assert!(why.contains("does not send here"), "{why}");
        clean(&objects);
        clean(&backup);
    }

    #[test]
    fn replace_keeps_the_mode_and_leaves_no_temp() {
        let dir = scratch("mode");
        let at = dir.join("7_a.jpg");
        put(&at, b"old");
        let want = fs::Permissions::from_mode(0o640);
        fs::set_permissions(&at, want).unwrap();
        replace_file(&at, b"new bytes").unwrap();
        assert_eq!(fs::read(&at).unwrap(), b"new bytes");
        assert_eq!(perm(&at), 0o640);
        // The rename went over the file, not beside it.
        assert_eq!(files(&dir), 1);
        clean(&dir);
    }

    #[test]
    fn a_new_name_takes_the_mode_of_the_present_name() {
        let dir = scratch("fresh-mode");
        let keep = dir.join("7_a.jpg");
        put(&keep, b"old");
        fs::set_permissions(&keep, fs::Permissions::from_mode(0o600)).unwrap();
        let mode = mode_of(&keep).unwrap();
        let at = dir.join("7_new.jpg");
        replace_mode(&at, b"new bytes", mode).unwrap();
        assert_eq!(fs::read(&at).unwrap(), b"new bytes");
        assert_eq!(perm(&at), 0o600);
        assert_eq!(files(&dir), 2);
        clean(&dir);
    }

    #[test]
    fn a_failed_replace_removes_the_temp() {
        let dir = scratch("mode-bad");
        let at = dir.join("7_a.jpg");
        mkdir(&at);
        assert!(replace_file(&at, b"new").is_err());
        assert_eq!(files(&dir), 1);
        clean(&dir);
    }

    #[test]
    fn a_new_file_is_written_once() {
        let dir = scratch("new");
        let at = dir.join("out.bin");
        write_new(&at, b"one").unwrap();
        assert!(write_new(&at, b"two").is_err());
        assert_eq!(fs::read(&at).unwrap(), b"one");
        clean(&dir);
    }

    #[test]
    fn wrong_arguments_are_refused() {
        let set: BTreeSet<u64> = [7u64].into_iter().collect();
        let only = args(&["--only=7"]);
        assert_eq!(arg_ids(&only, &set).unwrap(), vec![7]);
        assert!(arg_ids(&args(&[]), &set).unwrap().is_empty());
        let late = arg_ids(&args(&["--only=8"]), &set).unwrap_err();
        assert_eq!(late.text, "--only: id 8 is not a to_id of the map");
        assert_eq!(late.code, USAGE);
        let word = arg_ids(&args(&["--only=x"]), &set).unwrap_err();
        assert_eq!(word.code, USAGE);
        let bare = arg_ids(&args(&["--only="]), &set).unwrap_err();
        assert_eq!(bare.code, USAGE);
        assert!(check_flags("apply", &args(&["--write"])).is_ok());
        let bogus = check_flags("apply", &args(&["--nope=1"])).unwrap_err();
        assert_eq!(bogus.code, USAGE);
        let open = check_flags("apply", &args(&["--only"])).unwrap_err();
        assert_eq!(open.code, USAGE);
        assert!(check_flags("sql", &args(&["--commit"])).is_ok());
        assert!(check_flags("sql", &args(&["--undo"])).is_ok());
        let turned = check_flags("apply", &args(&["--commit"])).unwrap_err();
        assert_eq!(turned.code, USAGE);
        let files = check_flags("sql", &args(&["--objects=x"])).unwrap_err();
        assert_eq!(files.code, USAGE);
        let wrote = check_flags("backup", &args(&["--write"])).unwrap_err();
        assert_eq!(wrote.code, USAGE);
        let twice = args(&["--objects=a", "--objects=b"]);
        let gone = check_flags("apply", &twice).unwrap_err();
        assert_eq!(gone.text, "--objects is given twice");
        assert!(wants(&args(&["--write"]), "write"));
        assert!(!wants(&only, "write"));
        let split = split_flags(&args(&["--write", "apply"]));
        assert_eq!(split.0, vec!["--write".to_string()]);
        assert_eq!(split.1, vec!["apply".to_string()]);
    }

    #[test]
    fn a_missing_flag_is_a_wrong_argument() {
        let half = args(&["apply", "--objects=x", "--map=y"]);
        let err = run(&half).unwrap_err();
        assert_eq!(err.code, USAGE);
        assert!(err.text.contains("--backup"));
        let sql = run(&args(&["sql", "--map=y"])).unwrap_err();
        assert_eq!(sql.code, USAGE);
        assert!(sql.text.contains("--backup"));
        assert_eq!(run(&args(&["nope"])).unwrap_err().code, USAGE);
        assert_eq!(run(&args(&[])).unwrap_err().code, USAGE);
        assert_eq!(run(&args(&["apply", "extra"])).unwrap_err().code, USAGE);
    }

    #[test]
    fn only_a_plain_name_may_enter_sql() {
        assert!(safe_name("419111_fixed-escape-rope-002-csm2-ge1.jpg"));
        assert!(!safe_name("419111_it's.jpg"));
        assert!(!safe_name("419111_it s.jpg"));
        assert!(!safe_name("419111_Upper.jpg"));
        assert!(!safe_name("419111_a\\b.jpg"));
        assert!(!safe_name("419111_a.jpg; DROP TABLE cards"));
        assert!(!safe_name(""));
    }

    #[test]
    fn sql_names_every_table_it_touches() {
        let cards = vec![card_seven("a")];
        let text = sql_text(&cards, &[], false, false).unwrap();
        let mut lines = text.lines();
        let head = lines.next().unwrap_or_default();
        assert!(head.starts_with("-- cdn-reassign sql: "), "{head}");
        assert!(head.contains("1 cards"), "{head}");
        assert_eq!(lines.next(), Some("\\set ON_ERROR_STOP on"));
        assert_eq!(lines.next(), Some("BEGIN;"));
        assert!(text.contains("SET LOCAL lock_timeout = '10s';"));
        for table in &TABLES {
            let name = table.name;
            assert!(text.contains(&format!("UPDATE public.{name} AS t")));
            assert!(text.contains(&format!("CREATE TEMP TABLE before_{name}")));
        }
        assert!(text.contains("t.id::text = c.ct_id::text"));
        assert!(text.contains("homepage_object_key = c.new_webp_key"));
        assert!(text.contains("cdn_object_key = c.new_jpg_key"));
        assert!(text.contains("projected_at = now()"));
        assert!(text.contains("artwork_cluster_sort"));
        assert!(text.contains("GET DIAGNOSTICS done = ROW_COUNT;"));
        let shout = "RAISE EXCEPTION 'marketplace_cards: rows changed % instead of %'";
        assert!(text.contains(shout));
        assert!(text.contains("SELECT c.ct_id, s.name, s.cdn_image_url"));
        assert!(text.ends_with("ROLLBACK;\n"));
    }

    #[test]
    fn sql_moves_the_card_the_other_way_on_undo() {
        let cards = vec![card_seven("a")];
        let there = sql_text(&cards, &[], false, false).unwrap();
        let back = sql_text(&cards, &[], true, true).unwrap();
        // The row is id, then the old jpg address and the new one.
        let forward = "'https://cdn.pokoin.com/7_a.jpg', 'https://cdn.pokoin.com/7_new.jpg'";
        let reverse = "'https://cdn.pokoin.com/7_new.jpg', 'https://cdn.pokoin.com/7_a.jpg'";
        assert!(there.contains(forward), "{there}");
        assert!(back.contains(reverse), "{back}");
        assert!(!there.contains(reverse));
        assert!(back.ends_with("COMMIT;\n"));
        assert!(back.contains("new name back to the present one"));
    }

    #[test]
    fn sql_only_lists_the_chosen_cards() {
        let mut nine = card_seven("c");
        nine.id = 9;
        nine.present = Names {
            jpg: "9_c.jpg".to_string(),
            webp: "9_c_homepage.webp".to_string(),
        };
        nine.fresh = Some(Names {
            jpg: "9_new.jpg".to_string(),
            webp: "9_new_homepage.webp".to_string(),
        });
        nine.source.as_mut().unwrap().id = 7;
        let cards = vec![card_seven("a"), nine];
        let one = sql_text(&cards, &[9], false, false).unwrap();
        assert!(one.contains("-- cdn-reassign sql: 1 cards"));
        assert!(!one.contains("7_a.jpg"));
        assert!(one.contains("(9, 'https://cdn.pokoin.com/9_c.jpg'"));
        assert!(one.contains("9_new_homepage.webp"));
    }
}
