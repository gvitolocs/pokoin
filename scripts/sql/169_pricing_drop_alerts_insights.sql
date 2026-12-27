-- scripts/sql/169_pricing_drop_alerts_insights.sql
-- db: writer
-- phase: expand
--
-- Stores cross-market insights and Poko's downball assessment alongside each >=10%
-- daily repricing alert so Poko chat renders market context and opinion immediately
-- and consistently across reloads and devices. Expand-only: adds a defaulted column.

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

alter table public.seller_pricing_drop_alerts
  add column if not exists insights jsonb not null default '{}'::jsonb;

commit;
