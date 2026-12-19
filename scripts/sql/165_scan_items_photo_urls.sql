-- Mutable listing photo URLs on scan_items (max 2) matching marketplace_user_listings.photo_urls,
-- so attaching photos on ScanDesk never mutates the immutable `defaults_snapshot` column.
alter table public.scan_items
  add column if not exists photo_urls text[] not null default '{}'::text[];
