//! The external `7z` program, the archive hashes, and the signature of a month.
//!
//! The tool never unpacks anything itself: it runs `7z l -slt` on one archive to learn
//! what that archive holds, then `7z x -y -o<dir>` to put it into a folder that belongs
//! to this run alone, checks that the folder holds exactly what the listing named, and
//! goes on to read it. The folder is gone once the day inside it has been read, also
//! when reading it failed.
//!
//! The listing check is here because the tool trusts a program it does not police: an
//! extraction that silently dropped half the tree, or a dump that carries more than the
//! rows anyone expects, is a day whose row count nobody could explain afterwards.

use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use sha2::{Digest, Sha256};

use crate::dates::Day;
use crate::tree;
use crate::work::{Scratch, Work};

/// How much of the program's own complaint is worth carrying into our error.
const MESSAGE_CHARS: usize = 200;

/// How many differences of a failed check are worth naming.
const NAMED: usize = 5;

/// One day of a month, as the signature sees it: the name the archive or the
/// unpacked tree gave it, and the archive's SHA-256 where there is an archive.
pub struct Signed {
    pub name: String,
    pub sha256: Option<String>,
}

/// The program's exit as an error names it: its code, or the signal that left
/// it with none.
fn outcome(status: &std::process::ExitStatus) -> String {
    match status.code() {
        Some(code) => format!("exit status {code}"),
        None => format!("no exit status ({status})"),
    }
}

/// The program's own words, trimmed and short: enough to say which archive
/// `7z` choked on, not enough to bury the line the operator reads.
fn tail(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .trim()
        .chars()
        .take(MESSAGE_CHARS)
        .collect()
}

/// What one program run answered: its status and its standard output.
fn run(program: &Path, args: &[String], archive: &Path) -> Result<String, String> {
    let shown = archive.display().to_string();
    let program_shown = program.display().to_string();
    let output = Command::new(program)
        .args(args)
        .arg(archive)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|error| {
            format!("{shown}: cannot start the external program {program_shown}: {error}")
        })?;
    if !output.status.success() {
        let said = tail(&output.stderr);
        let status = outcome(&output.status);
        let said = if said.is_empty() {
            String::new()
        } else {
            format!(": {said}")
        };
        return Err(format!(
            "{shown}: the external program {program_shown} did not finish ({status}){said}"
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Unpack one archive into a fresh folder and hand back that folder. Both ways it
/// fails name the archive: a program that is not there, and one that was.
pub fn unpack(program: &Path, archive: &Path, work: &Work, day: Day) -> Result<Scratch, String> {
    let scratch = work.scratch(&day.iso())?;
    let out = format!("-o{}", scratch.path().display());
    run(program, &["x".to_string(), "-y".to_string(), out], archive)?;
    Ok(scratch)
}

/// The files one archive holds, as the archive names them.
///
/// `l -slt` is what `7z` prints for a machine rather than a person: one block of
/// `Key = Value` lines per member, the members separated by blank lines. A plain `l`
/// prints a table whose columns are cut for a terminal, which is the thing not to
/// compare a whole tree against.
pub fn listing(program: &Path, archive: &Path) -> Result<BTreeSet<String>, String> {
    let text = run(program, &["l".to_string(), "-slt".to_string()], archive)?;
    let files = members(&text);
    if files.is_empty() {
        return Err(format!(
            "{}: the listing of the archive names no file in it",
            archive.display()
        ));
    }
    Ok(files)
}

/// The paths of the file members of a `7z l -slt` listing.
///
/// What is assumed, from a capture of one real listing of these archives:
///
/// - a member is one block of lines that starts with `Path = ` and ends at its blank
///   line, and a block is a member only when it also carries an `Attributes = ` line —
///   the archive's own header block starts with `Path = ` too and has none, and counting
///   it would make the archive a file inside itself;
/// - the first word of `Attributes = ` holds `D` for a directory (`D drwxr-xr-x`) and is
///   `A` for a file (`A -rw-r--r--`), so a member is a file when that word has no `D`;
/// - paths are `/`-separated and carry the day folder as their first part.
pub fn members(listing: &str) -> BTreeSet<String> {
    let mut files = BTreeSet::new();
    let mut path = Option::<String>::None;
    let mut attributes = Option::<String>::None;
    for line in listing.lines() {
        let line = line.trim_end();
        if let Some(rest) = line.strip_prefix("Path = ") {
            if let (Some(held), Some(flags)) = (path.take(), attributes.take()) {
                if !flags.contains('D') {
                    files.insert(held);
                }
            }
            path = Some(rest.to_string());
        } else if let Some(rest) = line.strip_prefix("Attributes = ") {
            if path.is_some() {
                attributes = rest.split_whitespace().next().map(str::to_string);
            }
        } else if line.is_empty() {
            if let (Some(held), Some(flags)) = (path.take(), attributes.take()) {
                if !flags.contains('D') {
                    files.insert(held);
                }
            }
        }
    }
    if let (Some(held), Some(flags)) = (path.take(), attributes.take()) {
        if !flags.contains('D') {
            files.insert(held);
        }
    }
    files
}

/// The day folder an archive left behind, checked against the listing that archive was
/// unpacked under.
///
/// Three things have to hold: the folder holds exactly one entry, that entry is the day
/// folder the archive is named for, and the files under it are exactly the files the
/// listing named. Any other answer is an archive this run cannot vouch for, and the
/// error names the archive and the first few differences.
pub fn verify(
    scratch: &Scratch,
    day: Day,
    archive: &Path,
    listed: &BTreeSet<String>,
) -> Result<PathBuf, String> {
    let shown = archive.display().to_string();
    let root = scratch.path();
    let entries = fs::read_dir(root)
        .map_err(|error| format!("{shown}: cannot list what the program unpacked: {error}"))?;
    let mut tops = BTreeSet::new();
    for entry in entries {
        let entry = entry.map_err(|error| format!("{shown}: {error}"))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = entry
            .file_type()
            .map_err(|error| format!("{shown}/{name}: {error}"))?;
        if kind.is_symlink() {
            return Err(format!(
                "{shown}/{name}: the unpacked tree holds a symbolic link, which a dated \
                 dump does not"
            ));
        }
        tops.insert(format!("{name}{}", if kind.is_dir() { "/" } else { "" }));
    }
    let wanted = format!("{}/", day.iso());
    if tops.len() != 1 {
        return Err(format!(
            "{shown}: unpacked into {} top-level entries ({}), not the one day folder {}",
            tops.len(),
            tops.iter().cloned().collect::<Vec<_>>().join(", "),
            wanted
        ));
    }
    let only = tops.iter().next().expect("one entry");
    if *only != wanted {
        return Err(format!(
            "{shown}: unpacked into {only}, not the day folder {wanted} the archive is \
             named for"
        ));
    }
    let folder = root.join(day.iso());
    let walked = tree::walk_files(&folder)
        .map_err(|error| format!("{shown}: the unpacked tree: {error}"))?;
    let prefix = format!("{}/", day.iso());
    let held = walked
        .into_iter()
        .map(|file| format!("{prefix}{file}"))
        .collect::<BTreeSet<_>>();
    let missing = listed
        .difference(&held)
        .map(String::as_str)
        .take(NAMED)
        .collect::<Vec<_>>();
    let extra = held
        .difference(listed)
        .map(String::as_str)
        .take(NAMED)
        .collect::<Vec<_>>();
    if !missing.is_empty() || !extra.is_empty() {
        return Err(format!(
            "{shown}: the tree does not hold what the archive lists (missing [{}], \
             unexpected [{}], of {} listed files)",
            missing.join(", "),
            extra.join(", "),
            listed.len()
        ));
    }
    Ok(folder)
}

/// The SHA-256 of a file, hex, read in chunks, so an archive's size never decides
/// how much memory the run holds.
pub fn sha256_of(path: &Path) -> Result<String, String> {
    let shown = path.display().to_string();
    let mut file = std::fs::File::open(path).map_err(|error| format!("{shown}: {error}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("{shown}: {error}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// The month's `archive_signature`: SHA-256 over its days in date order, each one
/// as the day's name, then a tab and the archive's SHA-256 where there is an
/// archive, then a newline. An already unpacked tree has no archive, so its days
/// are hashed by name alone.
pub fn signature(days: &[Signed]) -> String {
    let mut hasher = Sha256::new();
    for day in days {
        hasher.update(day.name.as_bytes());
        if let Some(sha256) = &day.sha256 {
            hasher.update(*b"\t");
            hasher.update(sha256.as_bytes());
        }
        hasher.update(*b"\n");
    }
    hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A folder the test made and removes again, also when the test panics.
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
    }

    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn signed(name: &str, sha256: Option<&str>) -> Signed {
        Signed {
            name: name.to_string(),
            sha256: sha256.map(str::to_string),
        }
    }

    /// A capture of `7z l -slt` on one of these archives, cut to its header block, two
    /// folders and two files. The lines are the program's own, in its own order, and the
    /// elided middle of the real listing holds nothing the parser is told to read.
    const CAPTURE: &str = r#"7-Zip 26.00 (x64) : Copyright (c) 1999-2026 Igor Pavlov : 2026-02-12
 64-bit locale=en_US.UTF-8 Threads:12 OPEN_MAX:1024, ASM

Scanning the drive for archives:
1 file, 2127753 bytes (2078 KiB)

Listing archive: archives/prices-2024-02-08.ppmd.7z

--
Path = archives/prices-2024-02-08.ppmd.7z
Type = 7z
Physical Size = 2127753
Headers Size = 25936
Method = PPMD
Solid = +
Blocks = 1

----------
Path = 2024-02-08
Size = 0
Packed Size = 0
Modified = 2024-06-10 04:26:40.0000000
Attributes = D drwxr-xr-x
CRC =
Encrypted = -
Method =
Block =

Path = 2024-02-08/1
Size = 0
Packed Size = 0
Modified = 2024-06-10 04:26:39.0000000
Attributes = D drwxr-xr-x
CRC =
Encrypted = -
Method =
Block =

Path = 2024-02-08/1/100/prices
Size = 46
Packed Size =
Modified = 2024-06-10 04:33:11.0000000
Attributes = A -rw-r--r--
CRC = 0C721019
Encrypted = -
Method = PPMD:o32:mem30
Block = 0

Path = 2024-02-08/9/1030/prices
Size = 46
Packed Size =
Modified = 2024-06-10 04:33:11.0000000
Attributes = A -rw-r--r--
CRC = 0C721019
Encrypted = -
Method = PPMD:o32:mem30
Block = 0

Everything is Ok

Files: 65602
"#;

    /// The two files of `CAPTURE`, and nothing else.
    const CAPTURED: [&str; 2] = ["2024-02-08/1/100/prices", "2024-02-08/9/1030/prices"];

    fn tree_of(root: &Path, files: &[&str]) {
        for file in files {
            let path = root.join(file);
            fs::create_dir_all(path.parent().expect("a folder")).expect("a folder");
            fs::write(&path, b"{}").expect("a file");
        }
    }

    #[test]
    fn the_files_of_a_listing_are_the_members_that_are_not_folders() {
        let files = members(CAPTURE);
        let listed: Vec<&str> = files.iter().map(String::as_str).collect();
        assert_eq!(listed, CAPTURED, "the whole point of the parse");
        // The archive's own header block starts with `Path = ` and is not a member.
        assert!(
            !files.contains("archives/prices-2024-02-08.ppmd.7z"),
            "the archive was counted inside itself: {files:?}"
        );
        // A day folder and a category folder are not files either.
        assert!(!files.contains("2024-02-08"), "a folder was a file");
        assert!(!files.contains("2024-02-08/1"), "a folder was a file");
    }

    #[test]
    fn a_listing_whose_last_block_has_no_blank_line_still_counts() {
        // The program ends every member block with a blank line, and the capture says so;
        // a listing that was cut off mid-write has no such line at its end.
        assert!(
            CAPTURE.contains("Block = 0\n\n"),
            "the capture does not end a member block the way the program does"
        );
        let cut = "Path = 2024-02-08/1/100/prices\nSize = 46\nAttributes = A -rw-r--r--\n";
        let one = members(cut);
        assert_eq!(one.len(), 1, "{one:?}");
        assert!(one.contains("2024-02-08/1/100/prices"), "{one:?}");
        assert_eq!(members(CAPTURE.trim_end()).len(), CAPTURED.len());
        // A listing of nothing at all is the empty set, which `listing` refuses, and a
        // member without an attributes line is not a file: that line is the only thing
        // that tells the archive's own header block from a member.
        assert!(members("").is_empty());
        assert!(members("Path = 2024-02-08/1/100/prices\n").is_empty());
    }

    #[test]
    fn a_program_that_prints_no_listing_is_not_a_day() {
        let root = Gone::new("quiet-program");
        let archive = root.path().join("prices-2024-02-08.ppmd.7z");
        fs::write(&archive, b"not a 7z file at all").expect("a stand-in archive");
        let error = listing(Path::new("/bin/true"), &archive).expect_err("a listing of nothing");
        assert!(error.contains("names no file"), "{error}");
        assert!(error.contains("prices-2024-02-08.ppmd.7z"), "{error}");
    }

    #[test]
    fn a_listing_run_by_a_missing_program_names_the_archive() {
        let root = Gone::new("missing-listing");
        let archive = root.path().join("prices-2024-02-08.ppmd.7z");
        fs::write(&archive, b"not a 7z file at all").expect("a stand-in archive");
        let error = listing(Path::new("/nonexistent/7z"), &archive)
            .expect_err("a program that is not there cannot list");
        assert!(
            error.contains("cannot start the external program"),
            "{error}"
        );
        assert!(error.contains("/nonexistent/7z"), "{error}");
        assert!(error.contains("prices-2024-02-08.ppmd.7z"), "{error}");
    }

    #[test]
    fn a_program_that_refuses_the_archive_says_how() {
        let root = Gone::new("failing-program");
        let archive = root.path().join("prices-2024-02-08.ppmd.7z");
        fs::write(&archive, b"not a 7z file at all").expect("a stand-in archive");
        let error = listing(Path::new("/bin/false"), &archive)
            .expect_err("a program that fails cannot list");
        assert!(error.contains("did not finish"), "{error}");
        assert!(error.contains("exit status 1"), "{error}");
        assert!(error.contains("prices-2024-02-08.ppmd.7z"), "{error}");
        assert!(error.contains("/bin/false"), "{error}");
        let work = Work::open(root.path()).expect("a run folder");
        let error = unpack(
            Path::new("/bin/false"),
            &archive,
            &work,
            Day::exact("2024-02-08"),
        )
        .expect_err("a program that fails cannot unpack");
        assert!(error.contains("did not finish"), "{error}");
        assert!(error.contains("exit status 1"), "{error}");
        assert!(error.contains("prices-2024-02-08.ppmd.7z"), "{error}");
        assert!(error.contains("/bin/false"), "{error}");
    }

    #[test]
    fn a_program_that_is_not_there_is_named_with_the_archive_it_was_asked_for() {
        let root = Gone::new("missing-program");
        let work = Work::open(root.path()).expect("a run folder");
        let archive = root.path().join("prices-2024-02-08.ppmd.7z");
        fs::write(&archive, b"not a 7z file at all").expect("a stand-in archive");
        let error = unpack(
            Path::new("/nonexistent/7z"),
            &archive,
            &work,
            Day::exact("2024-02-08"),
        )
        .expect_err("a program that does not exist cannot run");
        assert!(
            error.contains("cannot start the external program"),
            "{error}"
        );
        assert!(error.contains("/nonexistent/7z"), "{error}");
        assert!(error.contains("prices-2024-02-08.ppmd.7z"), "{error}");
    }

    #[test]
    fn a_tree_the_archive_lists_is_the_day_folder() {
        let root = Gone::new("verify");
        let work = Work::open(root.path()).expect("a run folder");
        let day = Day::exact("2024-02-08");
        let scratch = work.scratch(&day.iso()).expect("an unpack folder");
        tree_of(scratch.path(), &CAPTURED);
        // A folder the listing holds and the tree holds empty is the same to a set of
        // files, which is all the rows can come from.
        fs::create_dir_all(scratch.path().join("2024-02-08/1/101")).expect("an empty group");
        let folder = verify(
            &scratch,
            day,
            Path::new("prices-2024-02-08.ppmd.7z"),
            &members(CAPTURE),
        )
        .expect("a tree that is the listing");
        assert_eq!(
            folder.file_name().expect("a folder name"),
            "2024-02-08",
            "{folder:?}"
        );
    }

    #[test]
    fn a_tree_that_is_not_the_archive_is_refused_with_the_archive_in_the_error() {
        let archive = Path::new("prices-2024-02-08.ppmd.7z");
        let day = Day::exact("2024-02-08");
        let listed = members(CAPTURE);
        let named = archive.display().to_string();

        let root = Gone::new("verify-mislabelled");
        let work = Work::open(root.path()).expect("a run folder");
        let scratch = work.scratch(&day.iso()).expect("an unpack folder");
        tree_of(
            scratch.path(),
            &["2024-02-09/1/100/prices", "2024-02-09/9/1030/prices"],
        );
        let error = verify(&scratch, day, archive, &listed).expect_err("another day's tree");
        assert!(error.contains(&named), "{error}");
        assert!(error.contains("2024-02-09/"), "{error}");

        let root = Gone::new("verify-two-tops");
        let work = Work::open(root.path()).expect("a run folder");
        let scratch = work.scratch(&day.iso()).expect("an unpack folder");
        tree_of(scratch.path(), &CAPTURED);
        tree_of(scratch.path(), &["other/1/100/prices"]);
        let error = verify(&scratch, day, archive, &listed).expect_err("two trees at once");
        assert!(error.contains("2 top-level entries"), "{error}");
        assert!(error.contains("other/"), "{error}");

        let root = Gone::new("verify-empty");
        let work = Work::open(root.path()).expect("a run folder");
        let scratch = work.scratch(&day.iso()).expect("an unpack folder");
        let error = verify(&scratch, day, archive, &listed).expect_err("nothing was unpacked");
        assert!(error.contains("0 top-level entries"), "{error}");

        let root = Gone::new("verify-missing");
        let work = Work::open(root.path()).expect("a run folder");
        let scratch = work.scratch(&day.iso()).expect("an unpack folder");
        tree_of(scratch.path(), &[CAPTURED[0]]);
        let error = verify(&scratch, day, archive, &listed).expect_err("half the archive");
        assert!(
            error.contains("missing [2024-02-08/9/1030/prices]"),
            "{error}"
        );

        let root = Gone::new("verify-extra");
        let work = Work::open(root.path()).expect("a run folder");
        let scratch = work.scratch(&day.iso()).expect("an unpack folder");
        let mut more = CAPTURED.to_vec();
        more.push("2024-02-08/1/100/notes");
        tree_of(scratch.path(), &more);
        let error = verify(&scratch, day, archive, &listed).expect_err("bytes nobody listed");
        assert!(
            error.contains("unexpected [2024-02-08/1/100/notes]"),
            "{error}"
        );
        assert!(error.contains("of 2 listed files"), "{error}");

        let root = Gone::new("verify-link");
        let work = Work::open(root.path()).expect("a run folder");
        let scratch = work.scratch(&day.iso()).expect("an unpack folder");
        tree_of(scratch.path(), &CAPTURED);
        fs::create_dir_all(root.path().join("elsewhere")).expect("a folder to point at");
        std::os::unix::fs::symlink(
            root.path().join("elsewhere"),
            scratch.path().join("a-short-cut"),
        )
        .expect("a link the test made");
        let error = verify(&scratch, day, archive, &listed).expect_err("a link in the tree");
        assert!(error.contains("a-short-cut"), "{error}");
        assert!(error.contains("symbolic link"), "{error}");
    }

    #[test]
    fn a_month_is_signed_over_the_framing_the_docs_state() {
        let root = Gone::new("signature");
        let forward = [
            signed("prices-2024-02-08.ppmd.7z", Some("aa")),
            signed("prices-2024-02-09.ppmd.7z", Some("bb")),
        ];
        // The same bytes, written by the test and hashed by the file hasher: the
        // signature is SHA-256 over name, tab, hash, newline, once per day, in order.
        let framing = root.path().join("framing");
        fs::write(
            &framing,
            b"prices-2024-02-08.ppmd.7z\taa\nprices-2024-02-09.ppmd.7z\tbb\n",
        )
        .expect("the framing written out");
        assert_eq!(
            signature(&forward),
            sha256_of(&framing).expect("a hash"),
            "the month is not signed over the framing it states"
        );
        assert_eq!(
            signature(&[]),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
            "an empty month is not the hash of nothing"
        );
    }

    #[test]
    fn a_month_is_signed_over_every_day_and_the_order_of_them() {
        let forward = [
            signed("prices-2024-02-08.ppmd.7z", Some("aa")),
            signed("prices-2024-02-09.ppmd.7z", Some("bb")),
        ];
        let back = [
            signed("prices-2024-02-09.ppmd.7z", Some("bb")),
            signed("prices-2024-02-08.ppmd.7z", Some("aa")),
        ];
        assert_ne!(
            signature(&forward),
            signature(&back),
            "the order of the days is ignored"
        );
        assert_ne!(
            signature(&forward),
            signature(&forward[..1]),
            "a day of the month is ignored"
        );
        assert_ne!(
            signature(&[signed("prices-2024-02-08.ppmd.7z", Some("aa"))]),
            signature(&[signed("prices-2024-02-08.ppmd.7z", Some("ab"))]),
            "an archive's bytes are ignored"
        );
        // A name that ends where the next one begins cannot forge the same hash.
        assert_ne!(
            signature(&[signed("ab", None)]),
            signature(&[signed("a", None), signed("b", None)]),
            "the days are not framed apart"
        );
        let root = Gone::new("unpacked-signature");
        let framing = root.path().join("days");
        fs::write(&framing, b"2024-02-08\n2024-02-09\n").expect("the framing written out");
        assert_eq!(
            signature(&[signed("2024-02-08", None), signed("2024-02-09", None)]),
            sha256_of(&framing).expect("a hash"),
            "an unpacked tree is hashed over its own framing"
        );
    }

    #[test]
    fn a_file_is_hashed_over_the_bytes_it_holds() {
        let root = Gone::new("hash");
        let empty = root.path().join("empty");
        fs::write(&empty, b"").expect("an empty file");
        assert_eq!(
            sha256_of(&empty).expect("a hash"),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        let abc = root.path().join("abc");
        fs::write(&abc, b"abc").expect("a file");
        assert_eq!(
            sha256_of(&abc).expect("a hash"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let gone = root.path().join("nowhere");
        let error = sha256_of(&gone).expect_err("a file that is not there");
        assert!(error.contains("nowhere"), "{error}");
    }
}
