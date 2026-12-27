//! The run's own folder under `--work`. Unpacked trees and the spooled rows live
//! inside it, and it leaves when the run does — also when the read failed
//! halfway, so a month that was refused is not remembered by anything on disk.
//!
//! A folder that could not be removed is said on standard error, with the path the
//! operator has to delete by hand, and it is the run's own answer: `finish` names what
//! is still there, and a run that left bytes behind does not end as though it had
//! cleaned up. Nothing of it is a fact about the process, which a test shares with
//! other tests.

use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The folder one run owns, and the paths inside `--work` it was refused to remove.
pub struct Work {
    dir: PathBuf,
    left: Vec<String>,
}

/// One archive unpacked, and the folder it was unpacked into.
#[derive(Debug)]
pub struct Scratch {
    dir: PathBuf,
}

/// The file the month's rows are written to before the script streams them.
pub struct Spool {
    path: PathBuf,
    shown: String,
    writer: BufWriter<fs::File>,
}

/// A name no second run can collide with, even one started in the same instant.
fn stamp() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_nanos())
        .unwrap_or(0)
}

/// Remove a folder the run owned. A filesystem that refuses the unlink is said, with
/// the path the operator has to delete by hand: the promise that a run leaves nothing
/// behind is only kept when the removal answers.
fn gone(dir: &Path, what: &str) -> Result<(), String> {
    match fs::remove_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(error) => Err(format!(
            "{what} {} cannot be removed: {error}",
            dir.display()
        )),
    }
}

impl Work {
    /// `--work`, plus this run's folder inside it.
    pub fn open(root: &Path) -> Result<Work, String> {
        fs::create_dir_all(root)
            .map_err(|error| format!("cannot use {} as the work dir: {error}", root.display()))?;
        let dir = root.join(format!("run-{}-{}", std::process::id(), stamp()));
        fs::create_dir(&dir).map_err(|error| {
            format!("cannot make {} inside the work dir: {error}", dir.display())
        })?;
        Ok(Work {
            dir,
            left: Vec::new(),
        })
    }

    /// The run's folder is removed and what is still there comes back, which is what ends
    /// a run that read everything non-zero. A run that gives up before this call still has
    /// the folder removed, by the drop; only the answer is lost, and that run is already
    /// answered with its error.
    pub fn finish(mut self) -> Vec<String> {
        self.leave();
        self.left.clone()
    }

    /// Remove the run's folder, saying and remembering what could not go. One path is
    /// attempted once, so the drop does not repeat what `finish` already did.
    fn leave(&mut self) {
        let shown = self.dir.display().to_string();
        if self.left.contains(&shown) || !self.dir.exists() {
            return;
        }
        if let Err(error) = gone(&self.dir, "the run folder") {
            eprintln!("{}: {error}", crate::NAME);
            self.left.push(shown);
        }
    }

    /// A fresh, empty folder for one archive.
    pub fn scratch(&self, tag: &str) -> Result<Scratch, String> {
        let dir = self.dir.join(format!("unpacked-{tag}"));
        fs::create_dir(&dir)
            .map_err(|error| format!("cannot make the unpack dir {}: {error}", dir.display()))?;
        Ok(Scratch { dir })
    }

    /// The file the month's `COPY` rows are spooled to.
    pub fn spool(&self) -> Result<Spool, String> {
        let path = self.dir.join("rows.copy");
        let shown = path.display().to_string();
        let file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .map_err(|error| format!("cannot make the spool file {shown}: {error}"))?;
        Ok(Spool {
            path,
            shown,
            writer: BufWriter::with_capacity(1 << 20, file),
        })
    }
}

impl Drop for Work {
    /// The backstop for a run that ended through `?` before it called `finish`.
    fn drop(&mut self) {
        self.leave();
    }
}

impl Scratch {
    pub fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for Scratch {
    /// The unpacked tree is the run's own copy of bytes the archive still holds,
    /// so it goes as soon as the day is read — whatever the read answered.
    fn drop(&mut self) {
        if let Err(error) = gone(&self.dir, "the unpacked tree") {
            eprintln!("{}: {error}", crate::NAME);
        }
    }
}

impl Spool {
    /// One `COPY` line, newline included.
    pub fn line(&mut self, line: &str) -> Result<(), String> {
        self.writer
            .write_all(line.as_bytes())
            .and_then(|()| self.writer.write_all(b"\n"))
            .map_err(|error| format!("cannot write the spool file {}: {error}", self.shown))
    }

    /// Everything written so far is on disk, so reading the file back sees the
    /// whole month.
    pub fn flush(&mut self) -> Result<(), String> {
        self.writer
            .flush()
            .map_err(|error| format!("cannot flush the spool file {}: {error}", self.shown))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    struct Gone(PathBuf);

    impl Gone {
        fn new(tag: &str) -> Gone {
            let dir = std::env::temp_dir().join(format!(
                "pokoin-tcgcsv-archive-{tag}-{}-{}",
                std::process::id(),
                stamp()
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

    #[test]
    fn the_run_folder_leaves_when_the_run_does() {
        let root = Gone::new("work");
        let dir = {
            let work = Work::open(root.path()).expect("a run folder");
            assert!(work.dir.is_dir());
            let scratch = work.scratch("2024-02-08").expect("an unpack folder");
            assert!(scratch.path().is_dir());
            work.dir.display().to_string()
        };
        assert!(
            !Path::new(&dir).exists(),
            "the run folder is still there: {dir}"
        );
    }

    #[test]
    fn a_scratch_folder_leaves_when_the_day_is_done_with_it() {
        let root = Gone::new("scratch");
        let work = Work::open(root.path()).expect("a run folder");
        let path = {
            let scratch = work.scratch("2024-02-08").expect("an unpack folder");
            fs::write(scratch.path().join("prices"), b"{}").expect("a file inside the tree");
            scratch.path().display().to_string()
        };
        assert!(
            !Path::new(&path).exists(),
            "the unpacked tree is still there: {path}"
        );
    }

    #[test]
    fn the_spool_holds_every_line_it_is_given() {
        let root = Gone::new("spool");
        let work = Work::open(root.path()).expect("a run folder");
        let path = {
            let mut spool = work.spool().expect("a spool file");
            spool.line("a\tb").expect("a line");
            spool.line("c\t\\N").expect("a second line");
            spool.flush().expect("a flushed spool");
            spool.path().to_path_buf()
        };
        let mut text = String::new();
        fs::File::open(&path)
            .expect("the spool file")
            .read_to_string(&mut text)
            .expect("the spool's bytes");
        assert_eq!(text, "a\tb\nc\t\\N\n");
    }

    #[test]
    fn no_second_run_shares_a_run_folder() {
        let root = Gone::new("two-runs");
        let first = Work::open(root.path()).expect("a run folder");
        let second = Work::open(root.path()).expect("a second run folder");
        assert_ne!(first.dir, second.dir);
    }

    /// A run that got every folder back says so with nothing. The answer is the run's own,
    /// so what another test of the same process did to its folders cannot be read here.
    #[test]
    fn a_run_that_removed_everything_it_promised_reports_nothing() {
        let root = Gone::new("gone-clean");
        let work = Work::open(root.path()).expect("a run folder");
        let scratch = work.scratch("2024-02-08").expect("an unpack folder");
        fs::write(scratch.path().join("prices"), b"{}").expect("a file inside the tree");
        let unpacked = scratch.path().to_path_buf();
        drop(scratch);
        assert!(
            !unpacked.exists(),
            "the unpacked tree is still there: {unpacked:?}"
        );
        let dir = work.dir.clone();
        let left = work.finish();
        assert!(
            left.is_empty(),
            "a clean run named a folder it left behind: {left:?}"
        );
        assert!(!dir.exists(), "the run folder is still there: {dir:?}");
    }

    #[test]
    fn a_removal_that_is_refused_names_the_path_and_marks_the_run() {
        let root = Gone::new("refused");
        // Not a permission trick, which a root user would win: a plain file is
        // something `remove_dir_all` refuses for everybody.
        let file = root.path().join("rows.copy");
        fs::write(&file, b"").expect("a file that is not a folder");
        let error =
            gone(&file, "the run folder").expect_err("a file cannot be removed as a folder");
        assert!(error.contains("the run folder"), "{error}");
        assert!(error.contains("rows.copy"), "{error}");
        assert!(error.contains("cannot be removed"), "{error}");
        assert!(file.exists(), "the refused path was removed anyway");
        // The run's own view of the same refusal: the path comes back from `finish`, once,
        // which is what ends the run non-zero.
        let shown = file.display().to_string();
        let work = Work {
            dir: file.clone(),
            left: Vec::new(),
        };
        assert_eq!(work.finish(), vec![shown], "the refusal was not remembered");
        assert!(file.exists(), "the refused folder went after all");
    }
}
