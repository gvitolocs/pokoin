-- scripts/sql/165_scan_items_photo_urls.sql
-- db: writer
-- phase: expand
--
-- Mutable listing photo URLs on `public.scan_items` (max 2, matching
-- `marketplace_user_listings.photo_urls`), so attaching listing photos on
-- ScanDesk never mutates the immutable `defaults_snapshot` column guarded by
-- `scan_items_guard_event`.

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

alter table public.scan_items
  add column if not exists photo_urls text[] not null default '{}'::text[];

commit;
