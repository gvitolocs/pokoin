//! Where the days live, and what one of them holds.
//!
//! An input is either a folder of dated archives or a folder of already unpacked
//! day trees, and both describe the same thing: `YYYY-MM-DD/<categoryId>/
//! <groupId>/prices`. Inside a day every path component is a number, because the
//! two ids a row carries only exist in that path.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::args::Input;
use crate::dates::Day;
use crate::prices::{read_prices_file, PriceRow};

/// The archive prefix TCGCSV gives every dated dump, and its suffix.
const ARCHIVE_PREFIX: &str = "prices-";
const ARCHIVE_SUFFIX: &str = ".ppmd.7z";

/// The whole shape of the name, which is what an error states.
const ARCHIVE_SHAPE: &str = "prices-YYYY-MM-DD.ppmd.7z";

/// Where a file sits, as an error names it: the archive or the tree it came from,
/// then the path inside it.
#[derive(Clone, Debug)]
pub struct Locator {
    origin: String,
    inside: String,
}

/// One day of the input, and how to get at its tree.
#[derive(Clone, Debug)]
pub enum Source {
    /// A dated archive: unpacked under `--work` before it is read, once.
    Archive { path: PathBuf, size_bytes: u64 },
    /// A day folder that is already there and is read where it stands.
    Unpacked { dir: PathBuf },
}

/// One row of a day, with the two ids that only the path of the file knows.
pub struct Row<'a> {
    pub day: Day,
    pub category_id: i32,
    pub group_id: i32,
    pub price: &'a PriceRow,
}

/// What a day contributed: the files it held, the rows they carried, and the same
/// two counts per category.
#[derive(Clone, Debug, Default)]
pub struct Tally {
    pub prices_files: usize,
    pub rows: u64,
    pub groups: u64,
    pub categories: BTreeMap<i32, CategoryTally>,
}

/// One category of one day.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CategoryTally {
    pub rows: u64,
    pub groups: u64,
}

impl Locator {
    /// The start of a path: a day folder inside an archive or inside a tree.
    pub fn day(origin: impl Into<String>, day: Day) -> Locator {
        Locator {
            origin: origin.into(),
            inside: day.iso(),
        }
    }

    fn with(&self, part: &str) -> Locator {
        Locator {
            origin: self.origin.clone(),
            inside: format!("{}/{part}", self.inside),
        }
    }

    /// A path component that is not a number, named as the component it is.
    pub fn component(&self, name: &str) -> Locator {
        self.with(name)
    }

    /// The category folder of a day.
    pub fn category(&self, category_id: i32) -> Locator {
        self.with(&category_id.to_string())
    }

    /// The one `prices` file of a group folder.
    pub fn prices(&self, category_id: i32, group_id: i32) -> String {
        self.category(category_id)
            .with(&format!("{group_id}/prices"))
            .shown()
    }

    pub fn shown(&self) -> String {
        format!("{}: {}", self.origin, self.inside)
    }
}

impl Source {
    /// A dated archive, with the byte size the report carries.
    fn archive(path: PathBuf, size_bytes: u64) -> Source {
        Source::Archive { path, size_bytes }
    }

    /// A day folder of an already unpacked tree.
    fn unpacked(dir: PathBuf) -> Source {
        Source::Unpacked { dir }
    }

    /// The name the month's signature and the report's `file` carry: the archive's
    /// file name, or the day folder's name.
    pub fn name(&self, day: Day) -> String {
        match self {
            Source::Archive { path, .. } => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| day.iso()),
            Source::Unpacked { .. } => day.iso(),
        }
    }

    /// The prefix that names a file inside this day.
    pub fn locator(&self, day: Day) -> Locator {
        match self {
            Source::Archive { path, .. } => Locator::day(path.display().to_string(), day),
            Source::Unpacked { dir } => {
                let root = dir.parent().unwrap_or(dir);
                Locator::day(root.display().to_string(), day)
            }
        }
    }

    /// The archive's own path, when this day still is one.
    pub fn archive_path(&self) -> Option<&Path> {
        match self {
            Source::Archive { path, .. } => Some(path),
            Source::Unpacked { .. } => None,
        }
    }

    pub fn size_bytes(&self) -> Option<u64> {
        match self {
            Source::Archive { size_bytes, .. } => Some(*size_bytes),
            Source::Unpacked { .. } => None,
        }
    }
}

/// The file name TCGCSV gives one day's archive. A run only reads the names the
/// folder holds, so this is here to let a test write one.
#[cfg(test)]
pub fn archive_name(day: Day) -> String {
    format!("{ARCHIVE_PREFIX}{}{ARCHIVE_SUFFIX}", day.iso())
}

fn name_of(entry: &fs::DirEntry) -> String {
    entry.file_name().to_string_lossy().into_owned()
}

/// Every day the input holds, in date order.
///
/// A name that is meant to be a day but is not one is refused, not passed over: a run
/// that quietly ignored `prices-2024-02-8.ppmd.7z` or a day folder spelled wrong would
/// report a month it never read. In an unpacked tree every entry is a day, so anything
/// else there is said too.
pub fn sources(input: &Input) -> Result<BTreeMap<Day, Source>, String> {
    let root: &Path = match input {
        Input::Archives(dir) | Input::Unpacked(dir) => dir,
    };
    let shown = root.display().to_string();
    let entries =
        fs::read_dir(root).map_err(|error| format!("{shown}: cannot be listed: {error}"))?;
    let mut found = BTreeMap::new();
    for entry in entries {
        let entry = entry.map_err(|error| format!("{shown}: cannot be listed: {error}"))?;
        let name = name_of(&entry);
        let here = format!("{shown}/{name}");
        let kind = entry
            .file_type()
            .map_err(|error| format!("{here}: {error}"))?;
        match input {
            Input::Archives(_) => {
                if !name.starts_with(ARCHIVE_PREFIX) {
                    continue;
                }
                let Some(day) = day_of_archive(&name) else {
                    return Err(format!(
                        "{here}: not a day's archive, which is named {ARCHIVE_SHAPE}"
                    ));
                };
                if !kind.is_file() {
                    return Err(format!("{here}: an archive that is not a plain file"));
                }
                let size_bytes = entry
                    .metadata()
                    .map(|meta| meta.len())
                    .map_err(|error| format!("{here}: {error}"))?;
                found.insert(day, Source::archive(entry.path(), size_bytes));
            }
            Input::Unpacked(_) => {
                let Ok(day) = crate::dates::parse_day(&name) else {
                    return Err(format!("{here}: not a YYYY-MM-DD day folder"));
                };
                if !kind.is_dir() {
                    return Err(format!("{here}: a day that is not a folder"));
                }
                found.insert(day, Source::unpacked(entry.path()));
            }
        }
    }
    Ok(found)
}

/// The day an archive name carries: `prices-2024-02-08.ppmd.7z` is 2024-02-08.
pub fn day_of_archive(name: &str) -> Option<Day> {
    let rest = name
        .strip_prefix(ARCHIVE_PREFIX)?
        .strip_suffix(ARCHIVE_SUFFIX)?;
    crate::dates::parse_day(rest).ok()
}

/// A folder name that is one of the two ids a row carries: plain digits, no sign, and
/// no leading zero. `+3` and `007` are numbers to a reader but not spellings the archive
/// ever wrote, so a folder named that way is a tree this tool was not built for.
fn identifier(name: &str) -> Option<i32> {
    if name.is_empty() || !name.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    if name.len() > 1 && name.starts_with('0') {
        return None;
    }
    name.parse::<i32>().ok()
}

/// The folders under `dir` whose names are ids, smallest first, each with the integer
/// its name carries.
fn numbered(dir: &Path, locator: &Locator) -> Result<Vec<(i32, PathBuf)>, String> {
    let entries = fs::read_dir(dir)
        .map_err(|error| format!("{}: cannot be listed: {error}", locator.shown()))?;
    let mut folders = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| format!("{}: {error}", locator.shown()))?;
        let name = name_of(&entry);
        let shown = locator.component(&name).shown();
        let Some(number) = identifier(&name) else {
            return Err(format!(
                "{shown}: a path component that is not an integer id"
            ));
        };
        let kind = entry
            .file_type()
            .map_err(|error| format!("{shown}: {error}"))?;
        if kind.is_symlink() {
            return Err(format!(
                "{shown}: a symbolic link, which a dated dump does not hold"
            ));
        }
        if !kind.is_dir() {
            return Err(format!("{shown}: a path component that is not a folder"));
        }
        folders.push((number, entry.path()));
    }
    folders.sort();
    Ok(folders)
}

/// Every plain file under `dir`, named by its path relative to `dir`, sorted.
///
/// The tree an archive left behind is checked against the archive's own listing with
/// this, so it sees the whole tree and not only the paths rows come from: a file the
/// listing has and the tree has not, or one the tree has and the listing has not, is a
/// day the run cannot answer for. A symbolic link is refused here too — it is neither
/// of those, and nothing in a dated dump is one.
pub fn walk_files(dir: &Path) -> Result<BTreeSet<String>, String> {
    let mut files = BTreeSet::new();
    let mut stack = vec![(String::new(), dir.to_path_buf())];
    while let Some((here, path)) = stack.pop() {
        let shown = path.display().to_string();
        let entries =
            fs::read_dir(&path).map_err(|error| format!("{shown}: cannot be listed: {error}"))?;
        for entry in entries {
            let entry = entry.map_err(|error| format!("{shown}: {error}"))?;
            let name = name_of(&entry);
            let inside = if here.is_empty() {
                name.clone()
            } else {
                format!("{here}/{name}")
            };
            let kind = entry
                .file_type()
                .map_err(|error| format!("{}: {error}", inside))?;
            if kind.is_symlink() {
                return Err(format!(
                    "{inside}: a symbolic link, which a dated dump does not hold"
                ));
            }
            if kind.is_dir() {
                stack.push((inside, entry.path()));
            } else {
                files.insert(inside);
            }
        }
    }
    Ok(files)
}

/// One day's tree, read in the order the import script uses: category, group, then
/// the order the file's own `results` array holds.
///
/// `emit` gets one row at a time, which is what keeps a month of twenty million
/// rows off the heap: `sql` hands it a spool file, `inspect` a closure that counts.
pub fn read_day(
    day_dir: &Path,
    day: Day,
    locator: &Locator,
    emit: &mut dyn FnMut(&Row) -> Result<(), String>,
) -> Result<Tally, String> {
    let mut tally = Tally::default();
    for (category_id, category_dir) in numbered(day_dir, locator)? {
        let categories = tally.categories.entry(category_id).or_default();
        let at = locator.category(category_id);
        for (group_id, group_dir) in numbered(&category_dir, &at)? {
            let shown = locator.prices(category_id, group_id);
            let file = group_dir.join("prices");
            let meta = fs::symlink_metadata(&file)
                .map_err(|_| format!("{shown}: a group folder without a prices file"))?;
            if meta.is_symlink() {
                return Err(format!(
                    "{shown}: a symbolic link, which a dated dump does not hold"
                ));
            }
            if !meta.is_file() {
                return Err(format!("{shown}: a prices entry that is not a plain file"));
            }
            let prices = read_prices_file(&file, &shown)?;
            tally.prices_files += 1;
            tally.rows += prices.len() as u64;
            tally.groups += 1;
            categories.rows += prices.len() as u64;
            categories.groups += 1;
            for price in &prices {
                emit(&Row {
                    day,
                    category_id,
                    group_id,
                    price,
                })?;
            }
        }
    }
    Ok(tally)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::copy;

    struct Gone(PathBuf);

    impl Gone {
        fn new(tag: &str) -> Gone {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|since| since.as_nanos())
                .unwrap_or(0);
            let dir = std::env::temp_dir().join(format!(
                "pokoin-tcgcsv-archive-{tag}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).expect("a temp folder the test can write");
            Gone(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }

        /// One group folder of one day, holding one `prices` file.
        fn group(&self, day: Day, category: i32, group: i32, body: &str) {
            let dir = self.day_dir(day).join(category.to_string());
            let dir = dir.join(group.to_string());
            fs::create_dir_all(&dir).expect("a group folder");
            fs::write(dir.join("prices"), body).expect("a prices file");
        }

        fn day_dir(&self, day: Day) -> PathBuf {
            self.path().join(day.iso())
        }
    }

    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn prices(elements: &[&str]) -> String {
        let joined = elements
            .iter()
            .map(|element| format!("{{{element}}}"))
            .collect::<Vec<_>>()
            .join(", ");
        format!(r#"{{"success": true, "errors": [], "results": [{joined}]}}"#)
    }

    fn counted(root: &Gone, day: Day) -> Result<Tally, String> {
        let locator = Locator::day(root.path().display().to_string(), day);
        read_day(&root.day_dir(day), day, &locator, &mut |_| Ok(()))
    }

    #[test]
    fn a_days_prices_files_rows_and_groups_are_counted() {
        let root = Gone::new("tree");
        let day = Day::exact("2024-02-08");
        let two = prices(&[
            r#""productId": 1, "subTypeName": "Normal""#,
            r#""productId": 2, "subTypeName": "Reverse Holofoil""#,
        ]);
        root.group(day, 3, 100, &two);
        root.group(day, 3, 7, &two);
        root.group(
            day,
            85,
            4,
            &prices(&[r#""productId": 9, "subTypeName": "X""#]),
        );
        let tally = counted(&root, day).expect("a clean day");
        assert_eq!(tally.prices_files, 3);
        assert_eq!(tally.rows, 5);
        assert_eq!(tally.groups, 3);
        let three = tally.categories.get(&3).copied().expect("category 3");
        assert_eq!((three.rows, three.groups), (4, 2));
        let eighty_five = tally.categories.get(&85).copied().expect("category 85");
        assert_eq!((eighty_five.rows, eighty_five.groups), (1, 1));
        let keys: Vec<i32> = tally.categories.keys().copied().collect();
        assert_eq!(keys, vec![3, 85]);
    }

    #[test]
    fn an_empty_results_array_counts_the_group_and_no_rows() {
        let root = Gone::new("tree-empty");
        let day = Day::exact("2024-02-08");
        root.group(day, 3, 100, r#"{"success": true, "results": []}"#);
        let tally = counted(&root, day).expect("a day that said nothing");
        assert_eq!((tally.prices_files, tally.rows, tally.groups), (1, 0, 1));
        let three = tally.categories.get(&3).copied().expect("category 3");
        assert_eq!((three.rows, three.groups), (0, 1));
    }

    #[test]
    fn a_group_folder_without_its_prices_file_is_refused() {
        let root = Gone::new("tree-no-file");
        let day = Day::exact("2024-02-08");
        root.group(
            day,
            3,
            100,
            &prices(&[r#""productId": 1, "subTypeName": "X""#]),
        );
        fs::remove_file(root.day_dir(day).join("3").join("100").join("prices"))
            .expect("the file the test wrote");
        let error = counted(&root, day).expect_err("a group folder with nothing to read");
        assert!(error.contains("2024-02-08/3/100/prices"), "{error}");
    }

    #[test]
    fn a_component_that_is_not_an_integer_or_not_a_folder_is_refused() {
        for (category, group, wanted) in [
            ("three", "100", "2024-02-08/three"),
            ("3", "ten", "2024-02-08/3/ten"),
        ] {
            let root = Gone::new("tree-component");
            let day = Day::exact("2024-02-08");
            let dir = root.day_dir(day).join(category).join(group);
            fs::create_dir_all(&dir).expect("a mislabelled folder");
            let error = counted(&root, day).expect_err("a path that carries no ids");
            assert!(error.contains(wanted), "{wanted} → {error}");
            assert!(error.contains("not an integer"), "{error}");
        }
        let root = Gone::new("tree-stray-file");
        let day = Day::exact("2024-02-08");
        root.group(
            day,
            3,
            100,
            &prices(&[r#""productId": 1, "subTypeName": "X""#]),
        );
        fs::write(root.day_dir(day).join("notes"), b"x").expect("a stray file in a day folder");
        let error = counted(&root, day).expect_err("a component that is not a folder");
        assert!(error.contains("2024-02-08/notes"), "{error}");
    }

    #[test]
    fn rows_come_out_in_category_then_group_then_file_order() {
        let root = Gone::new("tree-order");
        let day = Day::exact("2024-02-08");
        let one = |id: i64| format!(r#""productId": {id}, "subTypeName": "X""#);
        root.group(day, 85, 1, &prices(&[one(850).as_str()]));
        root.group(day, 3, 20, &prices(&[one(320).as_str()]));
        root.group(day, 3, 4, &prices(&[one(341).as_str(), one(342).as_str()]));
        let locator = Locator::day(root.path().display().to_string(), day);
        let mut lines = Vec::new();
        read_day(&root.day_dir(day), day, &locator, &mut |row| {
            lines.push(copy::row_line(row));
            Ok(())
        })
        .expect("a clean day");
        let ids: Vec<&str> = lines
            .iter()
            .map(|line| line.split('\t').nth(3).unwrap_or_default())
            .collect();
        assert_eq!(ids, vec!["341", "342", "320", "850"]);
    }

    #[test]
    fn an_archives_day_comes_from_the_name_tcgcsv_gives_it() {
        let day = Day::exact("2024-02-08");
        assert_eq!(day_of_archive(&archive_name(day)), Some(day));
        assert_eq!(day_of_archive("prices-2024-02-08.zip"), None);
        assert_eq!(day_of_archive("prices-2024-13-01.ppmd.7z"), None);
        assert_eq!(day_of_archive("2024-02-08.ppmd.7z"), None);
    }

    /// A folder of stand-in archives: only their names matter to a listing.
    fn archived(root: &Path, names: &[(&str, &[u8])]) {
        fs::create_dir_all(root).expect("an archive folder");
        for (name, bytes) in names {
            fs::write(root.join(name), bytes).expect("a stand-in archive");
        }
    }

    #[test]
    fn a_folder_of_archives_is_listed_by_day_with_the_bytes_it_holds() {
        let root = Gone::new("tree-archives");
        archived(
            root.path(),
            &[
                ("prices-2024-02-09.ppmd.7z", b"four"),
                ("prices-2024-02-08.ppmd.7z", b"three"),
                ("notes.txt", b"not an archive"),
                ("prices.tar.gz", b"not this tool's kind"),
            ],
        );
        let found = sources(&Input::Archives(root.path().to_path_buf())).expect("two days");
        let days: Vec<String> = found.keys().map(Day::iso).collect();
        assert_eq!(days, vec!["2024-02-08", "2024-02-09"]);
        let day = Day::exact("2024-02-08");
        let source = found.get(&day).expect("the eighth");
        assert_eq!(source.name(day), "prices-2024-02-08.ppmd.7z");
        assert_eq!(source.size_bytes(), Some(5));
        assert!(source.archive_path().is_some());
        assert!(matches!(source, Source::Archive { .. }));
    }

    #[test]
    fn a_name_that_means_a_day_but_is_not_one_is_refused() {
        for name in [
            "prices-2024-02-.ppmd.7z",
            "prices-2024-13-01.ppmd.7z",
            "prices-2024-2-08.ppmd.7z",
            "prices-2024-02-08.7z",
        ] {
            let root = Gone::new("tree-bad-archive");
            archived(root.path(), &[(name, b"three")]);
            let error = sources(&Input::Archives(root.path().to_path_buf()))
                .expect_err("a name that is not a day's archive");
            assert!(error.contains(name), "{name} → {error}");
            assert!(error.contains(ARCHIVE_SHAPE), "{name} → {error}");
        }
        let root = Gone::new("tree-archive-is-a-folder");
        fs::create_dir_all(root.path().join("prices-2024-02-08.ppmd.7z"))
            .expect("a folder wearing an archive's name");
        let error = sources(&Input::Archives(root.path().to_path_buf()))
            .expect_err("an archive that is a folder");
        assert!(
            error.contains("not a plain file"),
            "an archive folder passed: {error}"
        );
    }

    #[test]
    fn the_shape_an_error_promises_is_the_shape_a_name_is_made_from() {
        let day = Day::exact("2024-02-08");
        let named = archive_name(day).replace("2024-02-08", "YYYY-MM-DD");
        assert_eq!(named, ARCHIVE_SHAPE);
    }

    #[test]
    fn a_month_takes_the_days_that_fall_in_it() {
        let root = Gone::new("tree-month");
        archived(
            root.path(),
            &[
                ("prices-2024-02-08.ppmd.7z", b"a"),
                ("prices-2024-02-29.ppmd.7z", b"b"),
                ("prices-2024-03-01.ppmd.7z", b"c"),
                ("prices-2024-01-31.ppmd.7z", b"d"),
            ],
        );
        let february = Day::exact("2024-02-08").month();
        let found = sources(&Input::Archives(root.path().to_path_buf()))
            .expect("a folder of archives")
            .into_keys()
            .filter(|day| february.holds(*day))
            .collect::<Vec<_>>();
        let days: Vec<String> = found.iter().map(Day::iso).collect();
        assert_eq!(days, vec!["2024-02-08", "2024-02-29"]);
        assert!(found.iter().all(|day| day.month() == february));
    }

    #[test]
    fn an_unpacked_folder_is_listed_by_its_day_names() {
        let root = Gone::new("tree-unpacked");
        for day in ["2024-02-08", "2024-02-09"] {
            fs::create_dir_all(root.path().join(day)).expect("a day folder");
        }
        let found = sources(&Input::Unpacked(root.path().to_path_buf())).expect("two days");
        let days: Vec<String> = found.keys().map(Day::iso).collect();
        assert_eq!(days, vec!["2024-02-08", "2024-02-09"]);
        let day = Day::exact("2024-02-08");
        let source = found.get(&day).expect("the eighth");
        assert_eq!(source.name(day), "2024-02-08");
        assert_eq!(source.size_bytes(), None);
        assert_eq!(source.archive_path(), None);
        assert!(matches!(source, Source::Unpacked { .. }));
        assert_eq!(
            source.locator(day).shown(),
            format!("{}: 2024-02-08", root.path().display())
        );
    }

    #[test]
    fn a_tree_root_holds_day_folders_and_nothing_else() {
        for (stray, reason) in [
            ("2024-02", "not a YYYY-MM-DD day folder"),
            ("work", "not a YYYY-MM-DD day folder"),
            ("report.json", "not a YYYY-MM-DD day folder"),
            ("2024-02-30", "not a YYYY-MM-DD day folder"),
            ("2024-02-09", "a day that is not a folder"),
        ] {
            let root = Gone::new("tree-stray-root");
            fs::create_dir_all(root.path().join("2024-02-08")).expect("a day folder");
            let stray_path = root.path().join(stray);
            if stray.ends_with(".json") || stray == "work" || stray == "2024-02-09" {
                fs::write(&stray_path, b"").expect("a stray file");
            } else {
                fs::create_dir_all(&stray_path).expect("a stray folder");
            }
            let error = sources(&Input::Unpacked(root.path().to_path_buf()))
                .expect_err("something in the tree root that is not a day");
            assert!(error.contains(stray), "{stray} → {error}");
            assert!(error.contains(reason), "{stray} → {error}");
        }
    }

    #[test]
    fn a_folder_that_cannot_be_listed_names_itself() {
        let root = Gone::new("tree-unreadable");
        let missing = root.path().join("nowhere");
        let error = sources(&Input::Unpacked(missing.clone())).expect_err("no such folder");
        assert!(error.contains(&missing.display().to_string()), "{error}");
    }

    #[test]
    fn an_id_is_digits_alone_and_no_leading_zero() {
        for (name, wanted) in [
            ("3", Some(3)),
            ("0", Some(0)),
            ("1029", Some(1029)),
            ("007", None),
            ("+3", None),
            ("-3", None),
            ("3 ", None),
            ("٣", None),
            ("2147483648", None),
            ("", None),
        ] {
            assert_eq!(identifier(name), wanted, "the id {name:?}");
        }
    }

    #[test]
    fn a_folder_numbered_some_other_way_is_refused() {
        for category in ["03", "+3", " 3"] {
            let root = Gone::new("tree-id");
            let day = Day::exact("2024-02-08");
            let dir = root.day_dir(day).join(category).join("100");
            fs::create_dir_all(&dir).expect("a folder with a spelled id");
            fs::write(dir.join("prices"), r#"{"success": true, "results": []}"#)
                .expect("a prices file");
            let error = counted(&root, day).expect_err("an id the archive never wrote");
            assert!(error.contains(category), "{category} → {error}");
            assert!(error.contains("not an integer id"), "{category} → {error}");
        }
    }

    #[test]
    fn a_whole_tree_is_walked_for_the_files_it_holds() {
        let root = Gone::new("tree-walk");
        let day = Day::exact("2024-02-08");
        root.group(
            day,
            3,
            100,
            &prices(&[r#""productId": 1, "subTypeName": "X""#]),
        );
        root.group(day, 3, 101, r#"{"success": true, "results": []}"#);
        fs::create_dir_all(root.day_dir(day).join("3").join("100").join("deep"))
            .expect("a folder nobody reads");
        fs::write(
            root.day_dir(day)
                .join("3")
                .join("100")
                .join("deep")
                .join("more"),
            b"x",
        )
        .expect("a file nobody reads");
        let files = walk_files(root.path()).expect("the tree can be walked");
        let listed: Vec<&str> = files.iter().map(String::as_str).collect();
        assert_eq!(
            listed,
            vec![
                "2024-02-08/3/100/deep/more",
                "2024-02-08/3/100/prices",
                "2024-02-08/3/101/prices",
            ]
        );
    }

    #[test]
    fn a_walked_tree_that_holds_a_link_to_itself_is_refused() {
        let root = Gone::new("tree-walk-loop");
        let day = Day::exact("2024-02-08");
        root.group(
            day,
            3,
            100,
            &prices(&[r#""productId": 1, "subTypeName": "X""#]),
        );
        std::os::unix::fs::symlink(
            root.path().join(day.iso()).join("3"),
            root.path().join(day.iso()).join("3").join("again"),
        )
        .expect("a link the test made");
        let error = walk_files(root.path()).expect_err("a link is not a dump's file");
        assert!(error.contains("again"), "{error}");
        assert!(error.contains("symbolic link"), "{error}");
    }

    #[test]
    fn a_link_in_place_of_an_id_folder_is_refused() {
        let root = Gone::new("tree-link");
        let day = Day::exact("2024-02-08");
        root.group(
            day,
            3,
            100,
            &prices(&[r#""productId": 1, "subTypeName": "X""#]),
        );
        std::os::unix::fs::symlink(root.day_dir(day).join("3"), root.day_dir(day).join("9"))
            .expect("a link the test made");
        let error = counted(&root, day).expect_err("a day tree does not hold links");
        assert!(error.contains("2024-02-08/9"), "{error}");
        assert!(error.contains("symbolic link"), "{error}");
    }

    #[test]
    fn a_prices_file_that_is_a_link_is_refused() {
        let root = Gone::new("tree-link-file");
        let day = Day::exact("2024-02-08");
        root.group(
            day,
            3,
            100,
            &prices(&[r#""productId": 1, "subTypeName": "X""#]),
        );
        let held = root.path().join("elsewhere");
        fs::write(&held, r#"{"success": true, "results": []}"#).expect("a file outside the tree");
        fs::remove_file(root.day_dir(day).join("3").join("100").join("prices"))
            .expect("the file the test wrote");
        std::os::unix::fs::symlink(
            &held,
            root.day_dir(day).join("3").join("100").join("prices"),
        )
        .expect("a link the test made");
        let error = counted(&root, day).expect_err("a prices file that is a link");
        assert!(error.contains("2024-02-08/3/100/prices"), "{error}");
        assert!(error.contains("symbolic link"), "{error}");
    }
}
