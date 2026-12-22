-- reverts: scripts/sql/169_pricing_drop_alerts_insights.sql
-- db: writer
-- destructive: drops public.seller_pricing_drop_alerts.insights, removing cached
-- cross-market insight snapshots and Poko downball verdicts from recorded alerts;
-- alert rows, live listings, and pricing groups remain untouched.

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

alter table public.seller_pricing_drop_alerts
  drop column if exists insights;

commit;
