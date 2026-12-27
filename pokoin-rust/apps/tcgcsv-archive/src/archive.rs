//! The external `7z` program, the archive hashes, and the signature of a month.
//!
//! The tool never unpacks anything itself: it runs `7z x -y -o<dir> <archive>` for
//! one archive at a time into a folder that belongs to this run alone, and that
//! folder is gone once the day inside it has been read, also when reading it
//! failed.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use sha2::{Digest, Sha256};

use crate::dates::Day;
use crate::work::{Scratch, Work};

/// How much of the program's own complaint is worth carrying into our error.
const MESSAGE_CHARS: usize = 200;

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

/// Unpack one archive into a fresh folder and hand back that folder. Both ways it
/// fails name the archive: a program that is not there, and one that was.
pub fn unpack(program: &Path, archive: &Path, work: &Work, day: Day) -> Result<Scratch, String> {
    let shown = archive.display().to_string();
    let program_shown = program.display().to_string();
    let scratch = work.scratch(&day.iso())?;
    let out = format!("-o{}", scratch.path().display());
    let output = Command::new(program)
        .args(["x", "-y", &out])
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
    Ok(scratch)
}

/// The day folder inside an unpacked archive. TCGCSV names the tree after the day
/// the archive is for, and that name is what `observed_on` takes, so a folder
/// called otherwise is refused rather than imported under a date nobody asked for.
pub fn day_folder(scratch: &Scratch, day: Day, archive: &Path) -> Result<PathBuf, String> {
    let shown = archive.display().to_string();
    let wanted = scratch.path().join(day.iso());
    if wanted.is_dir() {
        return Ok(wanted);
    }
    let found = match std::fs::read_dir(scratch.path()) {
        Ok(entries) => entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(" "),
        Err(error) => return Err(format!("{shown}: cannot list the unpacked tree: {error}")),
    };
    Err(format!(
        "{shown}: unpacked without a {} folder inside it (found: {found})",
        day.iso()
    ))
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
    fn a_tree_without_the_archives_own_day_folder_names_that_archive() {
        let root = Gone::new("day-folder");
        let work = Work::open(root.path()).expect("a run folder");
        let scratch = work.scratch("2024-02-08").expect("an unpack folder");
        fs::create_dir(scratch.path().join("2024-02-09")).expect("a mislabelled day");
        let archive = Path::new("prices-2024-02-08.ppmd.7z");
        let error = day_folder(&scratch, Day::exact("2024-02-08"), archive)
            .expect_err("the day the archive names is not the day inside it");
        assert!(error.contains("prices-2024-02-08.ppmd.7z"), "{error}");
        assert!(error.contains("2024-02-08 folder"), "{error}");
        let found = day_folder(&scratch, Day::exact("2024-02-09"), archive)
            .expect("the day folder that is there");
        assert_eq!(found.file_name().expect("a folder name"), "2024-02-09");
    }

    #[test]
    fn a_month_is_signed_over_its_days_in_date_order() {
        let forward = &[
            signed("prices-2024-02-08.ppmd.7z", Some("aa")),
            signed("prices-2024-02-09.ppmd.7z", Some("bb")),
        ];
        let back = &[
            signed("prices-2024-02-09.ppmd.7z", Some("bb")),
            signed("prices-2024-02-08.ppmd.7z", Some("aa")),
        ];
        assert_eq!(signature(forward).len(), 64);
        assert_eq!(signature(forward), signature(forward), "unstable");
        assert_ne!(
            signature(forward),
            signature(back),
            "the order of days is ignored"
        );
        assert_ne!(
            signature(forward),
            signature(&[signed("prices-2024-02-08.ppmd.7z", Some("aa"))]),
            "a day of the month is ignored"
        );
        let unpacked = signature(&[signed("2024-02-08", None), signed("2024-02-09", None)]);
        assert_eq!(unpacked.len(), 64);
        assert_ne!(unpacked, signature(&[signed("2024-02-08", None)]));
    }

    #[test]
    fn a_program_that_refuses_the_archive_says_how() {
        let root = Gone::new("failing-program");
        let work = Work::open(root.path()).expect("a run folder");
        let archive = root.path().join("prices-2024-02-08.ppmd.7z");
        fs::write(&archive, b"not a 7z file at all").expect("a stand-in archive");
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
