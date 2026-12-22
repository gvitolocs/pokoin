-- reverts: scripts/sql/168_pricing_drop_alerts.sql
-- db: writer
-- destructive: drops public.seller_pricing_drop_alerts and its indexes, removing
-- recorded >=10% daily repricing alert history and pending review state; live
-- listings and pricing groups remain untouched.

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

drop index if exists public.idx_pricing_drop_alerts_batch;
drop index if exists public.idx_pricing_drop_alerts_seller_status;

drop table if exists public.seller_pricing_drop_alerts;

commit;
