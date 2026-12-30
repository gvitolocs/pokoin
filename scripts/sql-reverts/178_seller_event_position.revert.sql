-- scripts/sql-reverts/178_seller_event_position.revert.sql
-- reverts: scripts/sql/178_seller_event_position.sql
-- db: writer
-- destructive: drops the event position column and the two indexes 178 built, which
-- discards the order every stored cursor of the log was set from; the event rows
-- and their deliveries stay.
--
-- What has to be true before this runs:
--
--   * scripts/sql-reverts/179_seller_event_trigger.revert.sql first, and this file
--     refuses while that trigger is still on the listing table. A live trigger
--     writes events at a position; dropping the column under it leaves the rows it
--     wrote with no position and the reader's cursor pointing at nothing. The undo
--     of a release runs in that order too: 179's revert while the new application is
--     still up, only then that application back to a build from before, and this file
--     after both. An old build beside the trigger writes a second event for one
--     listing change and pages the log by id.
--   * no build that orders the cursor by `transaction` is running. The pair a tool
--     stored is meaningless here afterwards, so the revert is a restart for every
--     reader, not a pause: the same is true after a restore into a new cluster, and
--     re-applying this file is what gives the log a position again.
--
-- The event rows, their bodies and their deliveries stay, and so does everything
-- 171 added: listings keep their change numbers.

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

do $$ begin
  if exists (select 1
               from pg_trigger t
               join pg_class c on c.oid = t.tgrelid
               join pg_namespace n on n.oid = c.relnamespace
              where n.nspname = 'public'
                and c.relname = 'marketplace_user_listings'
                and t.tgname = 'marketplace_user_listings_event_trg'
                and t.tgenabled <> 'D') then
    raise exception 'scripts/sql/179_seller_event_trigger.sql is applied: run scripts/sql-reverts/179_seller_event_trigger.revert.sql first';
  end if;
end $$;

-- The index reads the column, so it goes first.
drop index if exists public.seller_api_events_seller_tx_idx;

-- 178's other statement. Without it a prune of the event log scans the delivery
-- queue for every row it deletes, which is what the file added the index for.
drop index if exists public.seller_webhook_deliveries_event_idx;

alter table public.seller_api_events
  drop column if exists transaction;

commit;
