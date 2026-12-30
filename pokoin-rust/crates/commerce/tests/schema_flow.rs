//! Keeps the throwaway table copies of the flow tests honest against the real
//! database layout.
//!
//! Two checks against `pokoin-rust/schema/marketplace.sql`, the production
//! layout with no rows:
//!
//! 1. every table in it can be selected from, so the layout really loads and
//!    stays readable;
//! 2. every column that a `pokoin-rust/crates/*/tests/sql/*.sql` copy creates
//!    also exists in the production layout, with the same type, the same
//!    "not null" and the same default.
//!
//! The layout and each copy are loaded into a scratch database of their own
//! (`schema_layout`, `schema_copy_…`), made and dropped by this test, so they
//! cannot collide with one another, and the database named by
//! `POKOIN_TEST_DATABASE_URL` only runs the `create`/`drop database` statements —
//! its own tables are left untouched. That matters because `scripts/check-fast
//! --db` points every test in the crate at one shared database.
//!
//! Differences that already exist today are listed in [`KNOWN_DIFFERENCES`] so
//! the test passes while they stand, fails on a new difference, and fails when
//! a listed one goes away. Do not edit the copies to match: a real change to
//! what production holds lands as a migration and updates that file, and a copy
//! that has drifted is fixed by editing the list here.
//!
//! ```text
//! docker run -d --rm --name pokoin-schema-flow-pg -e POSTGRES_PASSWORD=test \
//!   -p 127.0.0.1:55521:5432 --tmpfs /var/lib/postgresql postgres:19-alpine
//! POKOIN_TEST_DATABASE_URL=postgres://postgres:test@127.0.0.1:55521/postgres \
//!   cargo test -p pokoin-commerce --test schema_flow
//! ```
//!
//! Without `POKOIN_TEST_DATABASE_URL` the test is skipped. The database it names
//! does not have to be empty; its user has to be able to create and drop
//! databases, which is what the flow harness (`scripts/run-flow-tests.sh`,
//! `scripts/check-fast --db`) provides.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use sqlx::postgres::PgConnection;
use sqlx::Connection as _;

/// The production layout, relative to this crate: `pokoin-rust/schema/`.
const LAYOUT_FILE: &str = "../../schema/marketplace.sql";

/// The scratch database the layout is loaded into, so the given database is
/// never written to.
const LAYOUT_DB: &str = "schema_layout";

/// Every difference the copies have against the production layout today. One
/// line each, `file | schema.table.column | what differs`, matching the exact
/// text this test produces. A satellite table that lives in another database
/// has no counterpart in the marketplace layout, so all of its columns are
/// listed as missing.
const KNOWN_DIFFERENCES: &[&str] = &[
    "flow_riftbound_blueprints.sql | marketplace_riftbound.cardtrader_blueprints.editable_properties | column missing from the production layout",
    "flow_riftbound_blueprints.sql | marketplace_riftbound.cardtrader_blueprints.id | column missing from the production layout",
];

/// One catalog column, normalised through the server so a copy and the layout
/// written with different literal spacing still compare equal.
struct Column {
    data_type: String,
    not_null: bool,
    default: Option<String>,
}

/// `schema.table.column`, the type, the not-null flag and the default of every
/// ordinary or partitioned table column in the connected database.
const COLUMNS_SQL: &str = "
select n.nspname || '.' || c.relname || '.' || a.attname,
       pg_catalog.format_type(a.atttypid, a.atttypmod),
       a.attnotnull,
       pg_catalog.pg_get_expr(d.adbin, d.adrelid)
  from pg_catalog.pg_class c
  join pg_catalog.pg_namespace n on n.oid = c.relnamespace
  join pg_catalog.pg_attribute a on a.attrelid = c.oid
  left join pg_catalog.pg_attrdef d on d.adrelid = c.oid and d.adnum = a.attnum
 where a.attnum > 0 and not a.attisdropped
   and c.relkind in ('r', 'p')
   and n.nspname not in ('pg_catalog', 'information_schema', 'pg_toast')
 order by 1";

/// Every ordinary or partitioned table, as a schema-quoted name ready to
/// select from.
const TABLES_SQL: &str = "
select pg_catalog.quote_ident(n.nspname) || '.' || pg_catalog.quote_ident(c.relname)
  from pg_catalog.pg_class c
  join pg_catalog.pg_namespace n on n.oid = c.relnamespace
 where c.relkind in ('r', 'p')
   and n.nspname not in ('pg_catalog', 'information_schema', 'pg_toast')
 order by 1";

async fn read_columns(conn: &mut PgConnection) -> HashMap<String, Column> {
    sqlx::query_as::<_, (String, String, bool, Option<String>)>(COLUMNS_SQL)
        .fetch_all(&mut *conn)
        .await
        .expect("read the column layout")
        .into_iter()
        .map(|(key, data_type, not_null, default)| {
            (
                key,
                Column {
                    data_type,
                    not_null,
                    default,
                },
            )
        })
        .collect()
}

async fn run(conn: &mut PgConnection, sql: &str) {
    sqlx::raw_sql(sql)
        .execute(&mut *conn)
        .await
        .unwrap_or_else(|err| panic!("statement `{sql}` failed: {err}"));
}

/// `<name>_flow`'s own database URL with its database name swapped for `db`,
/// keeping the credentials, host, port and any query options.
fn db_url(url: &str, db: &str) -> String {
    let (before_query, query) = match url.split_once('?') {
        Some((head, tail)) => (head, Some(tail)),
        None => (url, None),
    };
    let head = before_query
        .rsplit_once('/')
        .map_or(before_query, |(head, _)| head);
    match query {
        Some(query) => format!("{head}/{db}?{query}"),
        None => format!("{head}/{db}"),
    }
}

/// A throwaway database name for a copy file, kept to the characters a
/// PostgreSQL identifier accepts.
fn copy_db_name(stem: &str) -> String {
    let mut name = String::from("schema_copy_");
    for ch in stem.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() || lower == '_' {
            name.push(lower);
        }
    }
    name.truncate(63);
    name
}

/// Every `crates/<crate>/tests/sql/*.sql` file of the workspace, sorted.
fn copy_files() -> Vec<PathBuf> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates");
    let mut found = Vec::new();
    for crate_entry in std::fs::read_dir(&crates)
        .unwrap_or_else(|err| panic!("no crates directory at {}: {err}", crates.display()))
    {
        let Ok(crate_entry) = crate_entry else {
            continue;
        };
        let sql_dir = crate_entry.path().join("tests/sql");
        let Ok(dir) = std::fs::read_dir(&sql_dir) else {
            continue;
        };
        for entry in dir.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) == Some("sql") {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// The `file` part of a difference line: the copy file's name.
fn file_label(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("unknown")
        .to_string()
}

/// What reading a scratch database back produced: its columns, any table whose
/// probe select failed, and the load error if the load itself failed.
struct Scratch {
    columns: HashMap<String, Column>,
    unreadable: Vec<String>,
    load_error: Option<String>,
}

/// Make a scratch database `db`, load `sql` into it, read its columns back, then
/// drop it — all through `admin`, so `admin`'s own database is never written to.
/// `probe` also selects from every table the load created and records any that
/// fail. The database is dropped before returning even when the load or a probe
/// fails, so a caller that panics next leaves nothing behind; a load error is
/// returned rather than raised here. Two runs of this test at once are not
/// needed, so the fixed `db` name is not made unique.
async fn load_scratch(
    admin: &mut PgConnection,
    url: &str,
    db: &str,
    sql: &str,
    probe: bool,
) -> Scratch {
    // `with (force)` so a backend still being reaped (a prior run's, or the
    // scratch connection closed below) cannot fail the drop.
    let drop_db = format!("drop database if exists {db} with (force)");
    run(admin, &drop_db).await;
    run(admin, &format!("create database {db}")).await;

    let mut columns = HashMap::new();
    let mut unreadable = Vec::new();
    let mut load_error = None;
    {
        let mut conn = PgConnection::connect(&db_url(url, db))
            .await
            .unwrap_or_else(|err| panic!("connect to the scratch database {db}: {err}"));
        run(&mut conn, "set check_function_bodies = off").await;
        match sqlx::raw_sql(sql).execute(&mut conn).await {
            Ok(_) => {
                if probe {
                    let tables: Vec<String> = sqlx::query_scalar::<_, String>(TABLES_SQL)
                        .fetch_all(&mut conn)
                        .await
                        .expect("list the scratch tables");
                    for table in &tables {
                        let stmt = format!("select 1 from {table} limit 0");
                        if let Err(err) = sqlx::raw_sql(&stmt).execute(&mut conn).await {
                            unreadable.push(format!("{table}: {err}"));
                        }
                    }
                }
                columns = read_columns(&mut conn).await;
            }
            Err(err) => load_error = Some(err.to_string()),
        }
        conn.close()
            .await
            .unwrap_or_else(|err| eprintln!("close scratch connection: {err}"));
    }

    run(admin, &drop_db).await;
    Scratch {
        columns,
        unreadable,
        load_error,
    }
}

#[tokio::test]
async fn the_flow_table_copies_match_the_production_layout() {
    let Ok(url) = std::env::var("POKOIN_TEST_DATABASE_URL") else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };

    let layout = Path::new(env!("CARGO_MANIFEST_DIR")).join(LAYOUT_FILE);
    let dump = std::fs::read_to_string(&layout)
        .unwrap_or_else(|err| panic!("read {}: {err}", layout.display()));

    // The given database only runs the create/drop statements inside
    // `load_scratch`; its own tables are left untouched, even when
    // `scripts/check-fast --db` has already filled it with the crate's other
    // tests.
    let mut admin = PgConnection::connect(&url).await.expect("test database");

    // (a) the layout loads into a scratch database of its own and every table in
    // it can be selected from.
    let layout_scratch = load_scratch(&mut admin, &url, LAYOUT_DB, &dump, true).await;
    if let Some(err) = layout_scratch.load_error {
        panic!("load the production layout: {err}");
    }
    if !layout_scratch.unreadable.is_empty() {
        let mut unreadable = layout_scratch.unreadable;
        unreadable.sort();
        panic!(
            "tables in the production layout that cannot be selected from:\n{}",
            unreadable.join("\n")
        );
    }
    let prod_columns = layout_scratch.columns;

    // (b) every copy column exists in the layout with the same type, not-null
    // and default, reported as one sorted message.
    let mut differences: Vec<String> = Vec::new();

    for path in copy_files() {
        let file = file_label(&path);
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("copy");
        let db = copy_db_name(stem);
        let content = std::fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("read {}: {err}", path.display()));

        let scratch = load_scratch(&mut admin, &url, &db, &content, false).await;
        if let Some(err) = scratch.load_error {
            panic!("load {}: {err}", path.display());
        }

        for (key, copy) in &scratch.columns {
            match prod_columns.get(key) {
                None => differences.push(format!(
                    "{file} | {key} | column missing from the production layout"
                )),
                Some(prod_col) => {
                    if copy.data_type != prod_col.data_type {
                        differences.push(format!(
                            "{file} | {key} | type: copy {}, production {}",
                            copy.data_type, prod_col.data_type
                        ));
                    }
                    if copy.not_null != prod_col.not_null {
                        differences.push(format!(
                            "{file} | {key} | not null: copy {}, production {}",
                            copy.not_null, prod_col.not_null
                        ));
                    }
                    if copy.default != prod_col.default {
                        differences.push(format!(
                            "{file} | {key} | default: copy {}, production {}",
                            copy.default.as_deref().unwrap_or("none"),
                            prod_col.default.as_deref().unwrap_or("none")
                        ));
                    }
                }
            }
        }
    }

    differences.sort();
    differences.dedup();
    let mut known: Vec<String> = KNOWN_DIFFERENCES
        .iter()
        .map(|line| (*line).to_string())
        .collect();
    known.sort();
    known.dedup();

    if differences != known {
        let mut message =
            String::from("the flow table copies differ from the production layout:\n");
        for line in &differences {
            let mark = if known.contains(line) { "ok  " } else { "NEW " };
            message.push_str(&format!("  {mark} {line}\n"));
        }
        for line in &known {
            if !differences.contains(line) {
                message.push_str(&format!("  GONE {line}\n"));
            }
        }
        panic!("{message}");
    }
}
