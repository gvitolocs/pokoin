-- scripts/sql-reverts/165_scan_items_photo_urls.revert.sql
-- reverts: scripts/sql/165_scan_items_photo_urls.sql
-- db: writer
-- destructive: drops public.scan_items.photo_urls along with any unsubmitted photo URLs staged on open scan items

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

alter table public.scan_items
  drop column if exists photo_urls;

commit;
