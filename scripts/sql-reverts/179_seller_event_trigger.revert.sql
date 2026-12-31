-- scripts/sql-reverts/179_seller_event_trigger.revert.sql
-- reverts: scripts/sql/179_seller_event_trigger.sql
-- db: writer
-- destructive: drops the listing event trigger and its function, which stops the
-- database writing an event for a listing change; the event rows, their bodies,
-- their positions and their deliveries stay.
--
-- What the release afterwards does: the application's own log path
-- (`log_listing_event` in `crates/commerce/src/seller_api.rs`) writes listing
-- events again, because the `pg_trigger` test in its insert finds no trigger. That
-- path covers the changes it enqueues an outbox row for and none of the others, so
-- a bulk reprice or a hard delete is unlogged until this file runs again.
--
-- The order of an undo: this file runs while the application build that reads the log
-- by the pair of 178 is still up, and only after it may that build go back to one from
-- before. An old build beside this trigger writes a second event for one listing
-- change — its own log path and the trigger, under two keys — and pages the log by
-- `id`, which is not the order the rows were written in.
--
-- 178's column and index stay: the reader orders by them whether the event came
-- from a trigger or from the application, and the rows already written keep their
-- positions. Run scripts/sql-reverts/178_seller_event_position.revert.sql only
-- after this one.
--
-- Run this before scripts/sql-reverts/171_listing_revision.revert.sql, never after
-- it: the trigger takes a delete's change number from 171's sequence, so a reverted
-- 171 under this trigger turns every listing delete into an error.

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

-- Trigger first (it depends on the function), then the function.
drop trigger if exists marketplace_user_listings_event_trg on public.marketplace_user_listings;
drop function if exists public.marketplace_listing_event_log();

commit;
