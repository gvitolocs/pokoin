-- Written after the apply (PH-V001); not run on production, at most on a throwaway copy.
-- reverts: scripts/sql/167_cardtrader_sync_decisions.sql
-- db: writer
-- destructive: drops public.cardtrader_sync_decisions, the ask-and-remember
-- decision queue for CardTrader reconcile (docs/CARDTRADER_SELLER_SYNC.md).
-- The rows are pending/remembered choices for CT-only and off-sale products; no
-- live listing is deleted, only the decision bookkeeping is removed.

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

drop index if exists public.idx_ct_sync_decisions_seller_state;

drop table if exists public.cardtrader_sync_decisions;

commit;