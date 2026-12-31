-- scripts/sql/178_seller_event_position.sql
-- db: writer
-- phase: expand
--
-- A position for a seller event, beside its id: the `transaction` column of
-- `seller_api_events` and the index the cursor read orders by (the spec's 3.1), and
-- the index a deleted event needs to find the deliveries that cascade to it.
-- The id alone is not a position. It comes from one global sequence shared by all
-- sellers and is drawn when the row is inserted, before the writing transaction
-- commits, so per seller it has holes by construction and two sellers' events
-- arrive in the order their transactions started, not the order they committed.
-- A transaction id says what happened and in which order: it is handed out to a
-- writer when it first changes something, and a transaction that committed earlier
-- holds a lower one.
--
-- Nothing notices this file on the day it runs. No release before it writes the
-- column and none reads it; from it on, every event insert that does not name the
-- column takes `pg_current_xact_id()` from the default, which is the position of
-- the transaction writing it, whether the application logged the event or a
-- trigger did. That is why this and `179_seller_event_trigger.sql` are two files
-- and not one: the reader has to be right before the trigger exists, because the
-- trigger is what makes an event whose commit order differs from its id order.
--
-- The cost of adding it. `seller_api_events` is pruned to a retention window, so
-- it holds every change of every connected seller of that whole window: a large
-- table, and the one place a rewrite would hurt. `pg_current_xact_id()` is a
-- stable function, so PostgreSQL evaluates it once here, stores the result as the
-- rows' missing value and changes no block: the statement is a catalog update, its
-- cost independent of how many rows are in the log. Every row already written
-- therefore reports the same `transaction` — this migration's own transaction id.
-- That is right for the cursor: this one is below every id any later writer will
-- take, so the whole old log sorts before every event written afterwards, and
-- inside it `id` — which is the insert order of one committed transaction — is the
-- tiebreaker. So `(seller_uid, transaction, id)` is a total order over old and new
-- rows together, a cursor of `("0", "0")` still reads everything, and no row
-- changes position behind a cursor that passed it.
-- One case the value cannot cover: a transaction that took its id *before* this
-- migration and writes an event after it sorts below the rows it could not have
-- seen. Run the file while the listing and order writes are quiet, which is also
-- what makes the ACCESS EXCLUSIVE lock of `add column` and the index build cheap;
-- `lock_timeout` turns a busy table into a refusal this run repeats rather than a
-- queue behind the job holding it.
--
-- The indexes are built in this transaction, so they are not `concurrent` and they
-- do block writes to the table each reads. On a busy table, run one of the two
-- `create index` statements by itself with `create index concurrently` before this
-- file — every statement here is guarded, so the run afterwards builds nothing
-- again and the schema is the same either way.
--
-- A transaction id is comparable only inside one database cluster. After a restore
-- into a new one — a dump, a clone, a failover — the ids of the restored rows are
-- the old cluster's and stand in no relation to the ones the new cluster hands out,
-- so the column has to be set again there (run its revert, then this file) and
-- every reader starts over from the beginning. A restore that leaves this file
-- unrun leaves a reader no position to order by.
--
-- Safe to run twice: every statement is guarded, and a run over an applied schema
-- moves no row and rebuilds no index.
--
-- Apply on the writer (`pokoin_marketplace` only; the Pi replica follows):
--   docker exec -i pokoin-marketplace-postgres-15t \
--     psql -U pokoin_marketplace -d pokoin_marketplace -v ON_ERROR_STOP=1 \
--     < scripts/sql/178_seller_event_position.sql
--
-- Undo: scripts/sql-reverts/178_seller_event_position.revert.sql

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

do $$ begin
  if to_regclass('public.seller_api_events') is null then
    raise exception 'apply scripts/sql/115_seller_api_grants.sql first: the seller event log is not here';
  end if;
  if to_regclass('public.seller_webhook_deliveries') is null then
    raise exception 'apply scripts/sql/115_seller_api_grants.sql first: the delivery queue is not here';
  end if;
end $$;

-- The event's position: the writing transaction's id. One shared value for the
-- rows already in the table, and the reason is in the header.
alter table public.seller_api_events
  add column if not exists transaction xid8 not null default pg_current_xact_id();

create index if not exists seller_api_events_seller_tx_idx
  on public.seller_api_events (seller_uid, transaction, id);

-- The other half of deleting an event. `seller_webhook_deliveries.event_pk` refers
-- to the event row `on delete cascade` (115:52) and the retention job of the spec's
-- 3.4 deletes events, so every prune removes deliveries by looking up the event they
-- were for. Nothing indexed `event_pk` on its own — the unique key leads with
-- `grant_id`, the pending index with `available_at` — so every such lookup scans the
-- whole queue.
create index if not exists seller_webhook_deliveries_event_idx
  on public.seller_webhook_deliveries (event_pk);

commit;
