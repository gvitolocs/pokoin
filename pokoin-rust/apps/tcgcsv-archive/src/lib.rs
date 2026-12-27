//! `pokoin-tcgcsv-archive` — TCGCSV's dated price archives turned into the script
//! that imports them into the separate `tcgprices` database.
//!
//! TCGCSV publishes one solid 7z per day, `prices-YYYY-MM-DD.ppmd.7z`, holding
//! `YYYY-MM-DD/<categoryId>/<groupId>/prices`. This tool reads those days and writes
//! text: either the report `inspect` asks for, or the one `psql` transaction `sql`
//! asks for, which the operator pipes into the database. It opens no network
//! connection, no database connection and reads no credentials, and it never unpacks
//! an archive itself — it runs the external `7z` and reads what that left behind.
//!
//! The modules are the questions the run asks, in the order it asks them:
//!
//! - `args` — the command line, and what each subcommand may be given.
//! - `dates` — the day and the month, as the archives, the partition and the import
//!   row name the same span of time.
//! - `work` — the run's own folder under `--work`, which leaves with the run.
//! - `archive` — the external program, the archive hashes, the month's signature.
//! - `tree` — where the days live and what one of them holds.
//! - `prices` — one `prices` file, and the rows it is allowed to become.
//! - `copy` — those rows as the `COPY` text the staging table takes.
//! - `sql` — the statements around the rows, and the order they run in.
//! - `report` — what `inspect` says it read.
//! - `run` — the two runs, which are everything above in one pass each.

mod archive;
mod args;
mod copy;
mod dates;
mod prices;
mod report;
mod run;
mod sql;
mod tree;
mod work;

pub use args::{parse, Command, Input, Inspect, Sql, NAME, USAGE};
pub use dates::{Day, Month};
pub use report::Summary;
pub use run::{inspect, sql};

/// The temporary table the month's rows are copied into.
pub const STAGING_ROWS: &str = "tcgcsv_archive_rows";

/// The same month's days, with the file name and hash each one came from.
pub const STAGING_FILES: &str = "tcgcsv_archive_files";

/// The `(observed_on, category_id)` pairs the copied rows hold, before the days the
/// database already covers are taken out of them.
pub const STAGING_PAIRS: &str = "tcgcsv_archive_pairs";

/// One run: the command line turned into a report or a script.
///
/// The exit code is `inspect`'s alone: a day that was there and was refused is listed
/// in its report and makes the run end non-zero.
pub fn dispatch(command: Command) -> Result<i32, String> {
    let named = command.name();
    match command {
        Command::Inspect(args) => {
            let summary = inspect(&args)?;
            summary.tell(named);
            Ok(if summary.failed > 0 { 1 } else { 0 })
        }
        Command::Sql(args) => {
            let stdout = std::io::stdout();
            let mut out = stdout.lock();
            let summary = sql(&args, &mut out)?;
            summary.tell(named);
            Ok(0)
        }
    }
}
