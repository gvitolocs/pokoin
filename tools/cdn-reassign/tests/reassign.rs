//! cdn-reassign from one end to the other: a throwaway objects directory, a
//! throwaway backup directory, a throwaway map. Every store lives under
//! `std::env::temp_dir()` and is removed when its test ends, also when the test
//! fails (the `Drop` runs while the panic unwinds).

use cdn_reassign::{cards_of, find_pairs, parse_map, run, sql_text, AppError, Card, ERR, USAGE};
use std::fs;
use std::path::{Path, PathBuf};

/// The name a failed write leaves behind, so the tests can look for it.
const TMP: &str = ".cdn-reassign-";

/// Where a stored address points, as the script writes it.
const CDN: &str = "https://cdn.pokoin.com/";

/// Three cards that move - each one gets the picture of the next id and a new
/// stem - and the fourth one, which only lends its picture.
const MOVERS: [(u64, u64, &str); 3] = [
    (101, 102, "rope-002-ge1"),
    (102, 103, "electropower-003-ge1"),
    (103, 104, "hammer-004-ge1"),
];

/// Every id of the chain, both columns of the map.
const IDS: [u64; 4] = [101, 102, 103, 104];

/// The map the tests run on.
fn chain() -> String {
    let mut out = String::new();
    for (to, from, stem) in MOVERS {
        out.push_str(&format!("{to}\t{from}\t{stem}\n"));
    }
    out
}

/// The full-size key of a card.
fn jpg(id: u64, slug: &str) -> String {
    format!("{id}_{slug}.jpg")
}

/// The grid tile key of a card.
fn webp(id: u64, slug: &str) -> String {
    format!("{id}_{slug}_homepage.webp")
}

/// The new stem the map gives a card, or None when it only lends a picture.
fn new_stem(id: u64) -> Option<&'static str> {
    MOVERS
        .iter()
        .find(|(to, _, _)| *to == id)
        .map(|(_, _, stem)| *stem)
}

/// The new full-size key of a card.
fn fresh_jpg(id: u64) -> String {
    let stem = new_stem(id).unwrap_or("");
    format!("{id}_{stem}.jpg")
}

/// The new grid tile key of a card.
fn fresh_webp(id: u64) -> String {
    let stem = new_stem(id).unwrap_or("");
    format!("{id}_{stem}_homepage.webp")
}

/// A card address as the script writes it.
fn lit(name: &str) -> String {
    let full = format!("{CDN}{name}");
    format!("'{full}'")
}

/// Every name in a directory.
fn names(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        out.push(entry.unwrap().file_name().to_string_lossy().into_owned());
    }
    out.sort();
    out
}

/// Any temporary file a failed write left behind.
fn temps(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in names(dir) {
        if name.starts_with(TMP) {
            out.push(name);
        }
    }
    out
}

struct Store {
    root: PathBuf,
    objects: PathBuf,
    backup: PathBuf,
    map: PathBuf,
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Store {
    /// A store with the map `text` and no card yet. `backups` is there so the
    /// backup directory has a parent, but the directory itself is not made:
    /// `backup` has to make it.
    fn open(name: &str, text: &str) -> Store {
        let tail = format!("cdn-reassign-test-{name}");
        let root = std::env::temp_dir().join(tail);
        let _ = fs::remove_dir_all(&root);
        let objects = root.join("objects");
        fs::create_dir_all(&objects).unwrap();
        let parents = root.join("backups");
        fs::create_dir_all(&parents).unwrap();
        let map = root.join("map.tsv");
        fs::write(&map, text).unwrap();
        Store {
            backup: parents.join("ge1"),
            root,
            objects,
            map,
        }
    }

    /// A card whose two files hold the picture of card `holds`.
    fn card(&self, id: u64, slug: &str, holds: u64) {
        let picture = format!("pic-{holds}");
        let tile = format!("tile-{holds}");
        fs::write(self.at(&jpg(id, slug)), picture).unwrap();
        fs::write(self.at(&webp(id, slug)), tile).unwrap();
    }

    /// The four cards of the chain, each still holding its own picture.
    fn filled(self) -> Store {
        self.card(101, "a", 101);
        self.card(102, "b", 102);
        self.card(103, "c", 103);
        self.card(104, "d", 104);
        self
    }

    fn at(&self, name: &str) -> PathBuf {
        self.objects.join(name)
    }

    /// What a card file holds now.
    fn text(&self, name: &str) -> String {
        read_there(&self.at(name))
    }

    /// What a backed-up file holds.
    fn kept_text(&self, name: &str) -> String {
        read_there(&self.backup.join(name))
    }

    fn has(&self, name: &str) -> bool {
        self.at(name).exists()
    }

    fn overwrite(&self, name: &str, text: &str) {
        fs::write(self.at(name), text).unwrap();
    }

    fn remove(&self, name: &str) {
        fs::remove_file(self.at(name)).unwrap();
    }

    fn remove_kept(&self, name: &str) {
        fs::remove_file(self.backup.join(name)).unwrap();
    }

    /// One command, with the directories it is given. `sql` reads the backup and
    /// writes no file, so it gets no objects directory.
    fn command(&self, words: &[&str]) -> Result<(), AppError> {
        let mut args: Vec<String> = words.iter().map(|word| word.to_string()).collect();
        let file = words.first().copied();
        if !matches!(file, Some("sql") | None) {
            let objects = format!("--objects={}", self.objects.display());
            args.push(objects);
        }
        let backup = format!("--backup={}", self.backup.display());
        let map = format!("--map={}", self.map.display());
        args.push(backup);
        args.push(map);
        run(&args)
    }

    /// The cards of the map, with the names the backup says are present.
    fn cards(&self) -> Vec<Card> {
        let mappings = parse_map(&chain()).unwrap();
        let present = find_pairs(&self.backup, &IDS).unwrap();
        cards_of(&present, &mappings).unwrap()
    }

    /// The script `sql` prints.
    fn script(&self, only: &[u64], back: bool, commit: bool) -> String {
        sql_text(&self.cards(), only, back, commit).unwrap()
    }
}

fn read_there(at: &Path) -> String {
    fs::read_to_string(at).unwrap_or_else(|e| panic!("{} is not readable: {e}", at.display()))
}

/// The name and the bytes of every file of a directory.
fn read_all(dir: &Path) -> Vec<(String, String)> {
    names(dir)
        .into_iter()
        .map(|name| {
            let text = fs::read_to_string(dir.join(&name)).unwrap();
            (name, text)
        })
        .collect()
}

/// A store whose four cards each hold their own picture.
fn open(name: &str) -> Store {
    Store::open(name, &chain()).filled()
}

#[test]
fn a_chain_of_four_cards_ends_right_in_two_steps() {
    let store = open("chain");
    store.command(&["backup"]).unwrap();
    assert_eq!(names(&store.backup).len(), 8);

    store.command(&["apply", "--only=101", "--write"]).unwrap();
    assert_eq!(store.text(&jpg(101, "a")), "pic-102");
    assert_eq!(store.text(&webp(101, "a")), "tile-102");
    // The new name of that card holds the same picture.
    assert_eq!(store.text(&fresh_jpg(101)), "pic-102");
    assert_eq!(store.text(&fresh_webp(101)), "tile-102");
    // A card nobody chose still holds its own picture, under its own name only.
    assert_eq!(store.text(&jpg(102, "b")), "pic-102");
    assert!(!store.has(&fresh_jpg(102)));
    assert_eq!(names(&store.objects).len(), 10);

    store.command(&["apply", "--write"]).unwrap();
    assert_eq!(store.text(&jpg(102, "b")), "pic-103");
    assert_eq!(store.text(&fresh_webp(102)), "tile-103");
    assert_eq!(store.text(&jpg(103, "c")), "pic-104");
    assert_eq!(store.text(&fresh_jpg(103)), "pic-104");
    assert_eq!(store.text(&webp(103, "c")), "tile-104");
    // The last card of the set only lends a picture: the map never writes it.
    assert_eq!(store.text(&jpg(104, "d")), "pic-104");
    assert_eq!(store.text(&webp(104, "d")), "tile-104");
    assert_eq!(names(&store.objects).len(), 14);
    assert!(temps(&store.objects).is_empty());

    // The next apply has nothing left to do, and writes nothing new.
    let done = names(&store.objects);
    store.command(&["apply", "--write"]).unwrap();
    assert_eq!(names(&store.objects), done);
    assert_eq!(store.text(&fresh_jpg(101)), "pic-102");
}

#[test]
fn a_dry_run_writes_nothing() {
    let store = open("dry");
    store.command(&["backup"]).unwrap();
    let before = names(&store.objects);
    let held = read_all(&store.objects);
    let kept = names(&store.backup);

    store.command(&["apply"]).unwrap();
    store.command(&["undo"]).unwrap();
    assert_eq!(names(&store.objects), before);
    assert_eq!(read_all(&store.objects), held);
    assert_eq!(names(&store.backup), kept);
    assert!(temps(&store.objects).is_empty());
}

#[test]
fn undo_removes_the_new_names() {
    let store = open("undo");
    store.command(&["backup"]).unwrap();
    let eight = names(&store.objects);
    store.command(&["apply", "--write"]).unwrap();
    assert_eq!(store.text(&jpg(101, "a")), "pic-102");
    assert!(store.has(&fresh_webp(103)));

    store.command(&["undo", "--write"]).unwrap();
    assert_eq!(names(&store.objects), eight);
    assert_eq!(store.text(&jpg(101, "a")), "pic-101");
    assert_eq!(store.text(&webp(102, "b")), "tile-102");
    assert_eq!(store.text(&jpg(103, "c")), "pic-103");
    assert_eq!(store.text(&jpg(104, "d")), "pic-104");
    // An undo leaves the store in a state apply accepts again.
    store.command(&["apply", "--write"]).unwrap();
    assert_eq!(store.text(&jpg(102, "b")), "pic-103");
    assert_eq!(store.text(&fresh_jpg(102)), "pic-103");
    assert!(temps(&store.objects).is_empty());
}

#[test]
fn foreign_bytes_stop_the_command_before_the_first_write() {
    let store = open("foreign");
    store.command(&["backup"]).unwrap();
    store.overwrite(&jpg(103, "c"), "a picture from somewhere else");

    let err = store.command(&["apply", "--write"]).unwrap_err();
    let why = err.text;
    assert_eq!(err.code, ERR);
    assert!(why.contains("103_c.jpg"), "{why}");
    assert!(why.contains("neither"), "{why}");
    // Not one card was touched, although two of them were ready.
    assert_eq!(store.text(&jpg(101, "a")), "pic-101");
    assert_eq!(store.text(&jpg(102, "b")), "pic-102");
    assert_eq!(names(&store.objects).len(), 8);
    assert!(temps(&store.objects).is_empty());
}

#[test]
fn a_foreign_picture_under_a_new_name_stops_the_command() {
    let store = open("stray");
    store.command(&["backup"]).unwrap();
    store.overwrite(&fresh_jpg(102), "a picture from somewhere else");

    let err = store.command(&["apply", "--write"]).unwrap_err();
    let why = err.text;
    assert_eq!(err.code, ERR);
    assert!(why.contains("electropower-003-ge1"), "{why}");
    assert!(why.contains("does not send here"), "{why}");
    // The card that was ready, and its new name, are still untouched.
    assert_eq!(store.text(&jpg(101, "a")), "pic-101");
    assert!(!store.has(&fresh_jpg(101)));
    assert_eq!(store.text(&jpg(102, "b")), "pic-102");
    assert_eq!(names(&store.objects).len(), 9);
    assert!(temps(&store.objects).is_empty());
}

#[test]
fn a_new_pair_written_beforehand_is_kept() {
    let store = open("resume");
    store.command(&["backup"]).unwrap();
    store.overwrite(&fresh_jpg(101), "pic-102");
    store.overwrite(&fresh_webp(101), "tile-102");

    store.command(&["apply", "--only=101", "--write"]).unwrap();
    assert_eq!(store.text(&jpg(101, "a")), "pic-102");
    assert_eq!(store.text(&fresh_jpg(101)), "pic-102");
    assert_eq!(store.text(&fresh_webp(101)), "tile-102");
    assert_eq!(names(&store.objects).len(), 10);
}

#[test]
fn a_missing_file_stops_the_command() {
    let store = open("missing");
    store.command(&["backup"]).unwrap();
    store.remove(&webp(103, "c"));

    let err = store.command(&["apply", "--write"]).unwrap_err();
    let why = err.text;
    assert_eq!(err.code, ERR);
    assert!(why.contains("id 103"), "{why}");
    assert_eq!(store.text(&jpg(101, "a")), "pic-101");
    assert_eq!(store.text(&jpg(102, "b")), "pic-102");
    assert_eq!(names(&store.objects).len(), 7);
}

#[test]
fn a_third_name_for_one_card_stops_the_command() {
    let store = open("double");
    store.command(&["backup"]).unwrap();
    store.overwrite("103_second.jpg", "pic-999");

    let err = store.command(&["apply", "--write"]).unwrap_err();
    let why = err.text;
    assert_eq!(err.code, ERR);
    assert!(why.contains("103_second.jpg"), "{why}");
    assert!(why.contains("no name"), "{why}");
    assert_eq!(store.text(&jpg(101, "a")), "pic-101");
    assert_eq!(store.text(&jpg(102, "b")), "pic-102");
    assert_eq!(names(&store.objects).len(), 9);
}

#[test]
fn an_incomplete_backup_stops_the_command() {
    let store = open("hole");
    store.command(&["backup"]).unwrap();
    store.remove_kept(&webp(102, "b"));

    let err = store.command(&["apply", "--write"]).unwrap_err();
    let why = err.text;
    assert_eq!(err.code, ERR);
    assert!(why.contains("incomplete"), "{why}");
    assert_eq!(store.text(&jpg(101, "a")), "pic-101");
    assert!(temps(&store.objects).is_empty());
}

#[test]
fn backup_twice_is_fine_and_refuses_other_bytes() {
    let store = open("twice");
    store.command(&["backup"]).unwrap();
    let kept = names(&store.backup);
    assert_eq!(kept.len(), 8);
    assert!(kept.contains(&"101_a.jpg".to_string()));

    // The same pictures again: nothing to refuse, nothing new written.
    store.command(&["backup"]).unwrap();
    assert_eq!(names(&store.backup), kept);
    assert_eq!(store.kept_text(&jpg(102, "b")), "pic-102");

    store.overwrite(&jpg(102, "b"), "a different picture");
    let err = store.command(&["backup"]).unwrap_err();
    let why = err.text;
    assert_eq!(err.code, ERR);
    assert!(why.contains("already backed up"), "{why}");
    assert_eq!(store.kept_text(&jpg(102, "b")), "pic-102");
    assert_eq!(names(&store.backup), kept);
}

#[test]
fn a_backup_after_apply_keeps_the_snapshot_it_made() {
    let store = open("late");
    store.command(&["backup"]).unwrap();
    let kept = names(&store.backup);
    store.command(&["apply", "--write"]).unwrap();

    // The present files now hold the moved bytes, so a second backup has to
    // refuse them: the undo needs what it already saved.
    let err = store.command(&["backup"]).unwrap_err();
    assert_eq!(err.code, ERR);
    assert!(err.text.contains("already backed up"), "{}", err.text);
    assert_eq!(names(&store.backup), kept);
    assert_eq!(store.kept_text(&jpg(101, "a")), "pic-101");
    store.command(&["undo", "--write"]).unwrap();
    assert_eq!(store.text(&jpg(101, "a")), "pic-101");
}

#[test]
fn wrong_maps_are_refused() {
    let bad = [
        ("map is empty", ""),
        ("map is empty", "# only a comment\n"),
        ("is not to_id<TAB>from_id<TAB>new_stem", "101 102 rope\n"),
        ("repeats line 1", "101\t102\trope\n101\t103\tnest\n"),
        ("is also its from_id", "101\t101\trope\n"),
        ("is not digits", "10x\t102\trope\n"),
        (
            "is not a lower case hyphenated stem",
            "101\t102\trope_002\n",
        ),
        ("is not a lower case hyphenated stem", "101\t102\t\n"),
    ];
    for (index, (want, text)) in bad.iter().enumerate() {
        let name = format!("map-{index}");
        let store = Store::open(&name, text).filled();
        let err = store.command(&["backup"]).unwrap_err();
        let why = err.text;
        assert_eq!(err.code, ERR, "{name}: {why}");
        assert!(why.contains(*want), "{want}: {why}");
        assert!(parse_map(text).is_err(), "{name}");
        // The refusal comes before anything is made or written.
        assert_eq!(names(&store.objects).len(), 8, "{name}");
        assert!(!store.backup.exists(), "{name}");
    }
}

#[test]
fn a_new_stem_equal_to_the_present_one_is_refused() {
    let store = Store::open("same-stem", "101\t102\ta\n").filled();
    let err = store.command(&["backup"]).unwrap_err();
    let why = err.text;
    assert_eq!(err.code, ERR);
    assert!(why.contains("already has"), "{why}");
    assert!(!store.backup.exists());
    assert_eq!(store.text(&jpg(101, "a")), "pic-101");
}

#[test]
fn wrong_arguments_are_refused() {
    let store = open("args");
    store.command(&["backup"]).unwrap();
    // 104 lends a picture but is never a to_id of the map.
    let late = store
        .command(&["apply", "--only=104", "--write"])
        .unwrap_err();
    let why = late.text;
    assert_eq!(late.code, USAGE);
    assert!(why.contains("not a to_id"), "{why}");
    let unknown = store.command(&["apply", "--nope=1"]).unwrap_err();
    assert_eq!(unknown.code, USAGE);
    let switch = store.command(&["backup", "--write"]).unwrap_err();
    assert_eq!(switch.code, USAGE);
    let narrowed = store.command(&["backup", "--only=101"]).unwrap_err();
    assert_eq!(narrowed.code, USAGE);
    // A file command has no direction, and the script has no files to write.
    let moved = store.command(&["apply", "--undo"]).unwrap_err();
    assert_eq!(moved.code, USAGE);
    let turned = store.command(&["undo", "--commit"]).unwrap_err();
    assert_eq!(turned.code, USAGE);
    let printed = store.command(&["sql", "--write"]).unwrap_err();
    assert_eq!(printed.code, USAGE);
    let command = store.command(&["paste"]).unwrap_err();
    assert_eq!(command.code, USAGE);
    assert_eq!(store.text(&jpg(101, "a")), "pic-101");
    assert_eq!(store.text(&jpg(102, "b")), "pic-102");
}

#[test]
fn apply_before_the_backup_is_refused() {
    let store = open("nobackup");
    let err = store.command(&["apply", "--write"]).unwrap_err();
    let why = err.text;
    assert_eq!(err.code, ERR);
    assert!(why.contains("run backup first"), "{why}");
    assert_eq!(store.text(&jpg(101, "a")), "pic-101");
    assert!(!store.backup.exists());
    let sql = store.command(&["sql"]).unwrap_err();
    assert_eq!(sql.code, ERR);
    assert!(sql.text.contains("run backup first"), "{}", sql.text);
}

#[test]
fn a_backup_folder_without_a_parent_is_refused() {
    let store = open("noparent");
    fs::remove_dir_all(store.root.join("backups")).unwrap();
    let err = store.command(&["backup"]).unwrap_err();
    let why = err.text;
    assert_eq!(err.code, ERR);
    assert!(why.contains("parent"), "{why}");
    // Nothing is made: neither the folder, nor one copy inside it.
    assert!(!store.backup.exists());
    assert!(!store.root.join("backups").exists());
    assert_eq!(names(&store.objects).len(), 8);
}

#[test]
fn the_script_moves_both_names_of_every_card() {
    let store = open("script");
    store.command(&["backup"]).unwrap();
    let text = store.script(&[], false, false);
    let mut lines = text.lines();
    let head = lines.next().unwrap_or_default();
    assert!(head.starts_with("-- cdn-reassign sql: "), "{head}");
    assert!(head.contains("3 cards"), "{head}");
    assert_eq!(lines.next(), Some("\\set ON_ERROR_STOP on"));
    assert_eq!(lines.next(), Some("BEGIN;"));
    assert!(text.ends_with("ROLLBACK;\n"));
    let kept = lit("101_a.jpg");
    let fresh = lit("101_rope-002-ge1.jpg");
    let there = format!("{kept}, {fresh}");
    assert!(text.contains(&there), "{text}");
    let tile = "'102_b_homepage.webp', '102_electropower-003-ge1_homepage.webp'";
    assert!(text.contains(tile), "{text}");
    assert!(text.contains("(103, "));
    // The card that only lends a picture keeps its own address in the store.
    assert!(!text.contains("(104, "));
}

#[test]
fn the_script_commits_only_when_told_to() {
    let store = open("commit");
    store.command(&["backup"]).unwrap();
    assert!(store.script(&[], false, false).ends_with("ROLLBACK;\n"));
    assert!(store.command(&["sql"]).is_ok());

    let sent = store.script(&[], false, true);
    assert!(sent.ends_with("COMMIT;\n"));
    assert!(!sent.contains("ROLLBACK;"));
    assert!(store.command(&["sql", "--commit"]).is_ok());
}

#[test]
fn the_script_undoes_itself() {
    let store = open("swap");
    store.command(&["backup"]).unwrap();
    let there = store.script(&[], false, true);
    let back = store.script(&[], true, true);
    let old = lit("103_c.jpg");
    let new = lit("103_hammer-004-ge1.jpg");
    let forward = format!("{old}, {new}");
    let reverse = format!("{new}, {old}");
    assert!(there.contains(&forward) && !there.contains(&reverse));
    assert!(back.contains(&reverse), "{back}");
    assert!(back.contains("new name back to the present one"));
    assert!(back.ends_with("COMMIT;\n"));
    assert!(store.command(&["sql", "--undo", "--commit"]).is_ok());
}

#[test]
fn only_limits_the_cards_of_the_script() {
    let store = open("only");
    store.command(&["backup"]).unwrap();
    let one = store.script(&[102], false, false);
    assert!(one.contains("(102, "));
    assert!(!one.contains("(101, "));
    assert!(!one.contains("(103, "));
    assert!(one.contains("102_electropower-003-ge1_homepage.webp"));
    let two = store.script(&[102, 103], false, false);
    assert!(two.contains("(102, ") && two.contains("(103, "));
    assert!(!two.contains("(101, "));
}
