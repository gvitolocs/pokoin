# `marketplace.sql`

`marketplace.sql` is the layout of the marketplace database as it runs in
production. It holds its tables, views, indexes, constraints, sequences and
triggers, and only the functions those need: no rows, no owners and no grants, and
no other functions. It loads into an empty PostgreSQL 19 on its own. Its header
records the source version (PostgreSQL 19.0) and the date it was taken.

## How it was made, and how to refresh it

The file is a `pg_dump --schema-only --no-owner --no-privileges` of the
marketplace database: `--schema-only` leaves the rows out, and `--no-owner` plus
`--no-privileges` leave the owner and grant lines out, so what is left loads into
an empty database on its own. **The lead makes the dump, because it needs access
to the production server** — the connection is theirs, and is not written down
here. After a migration that changes what production holds, refresh the file in
the same pull request:

1. Dump the current layout with `pg_dump --schema-only --no-owner --no-privileges`,
   from the lead's connection to the marketplace database.
2. Trim the result: leave out the backup tables and every object this repository
   does not name, and drop any function that no table, view, index or trigger needs.
   The file is therefore not a copy of all the database's functions.
3. Replace `marketplace.sql` with that, and update the header comment to the
   version and date it was taken from.
4. Run the layout check on Postgres 19 in the same pull request, either way:
   `POKOIN_FLOW_ADMIN_URL=<localhost postgres URL> scripts/run-flow-tests.sh`
   (the script takes no test-name argument, so this runs all flow tests), or
   `POKOIN_TEST_DATABASE_URL=<any database whose user may create databases> cargo
   test -p pokoin-commerce --test schema_flow`. The database it points at need not
   be empty: the layout and each copy load into a scratch database of their own, so
   the given one is only used to create and drop those.

Do not edit the file by hand. A real change to what production holds starts as a
migration in `scripts/sql/`, and the same pull request refreshes this file to
carry that change. `pokoin-rust/crates/commerce/tests/schema_flow.rs` compares the
throwaway table copies the flow tests build against this layout, so a copy that
drifts from production is caught in CI.
