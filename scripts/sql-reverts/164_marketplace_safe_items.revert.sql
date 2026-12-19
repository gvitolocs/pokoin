-- scripts/sql-reverts/164_marketplace_safe_items.revert.sql
-- reverts: scripts/sql/164_marketplace_safe_items.sql
-- db: writer
-- destructive: drops public.marketplace_safe_items and its indexes along with all stored Safe binder rows

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

drop table if exists public.marketplace_safe_items;

commit;
