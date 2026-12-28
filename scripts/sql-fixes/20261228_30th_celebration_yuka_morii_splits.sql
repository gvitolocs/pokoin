-- Split misgrouped 30th Celebration Yuka Morii items (2026-12-28).
--
-- 1. Yuka Morii's 30th Celebration Ultra Ball (ct_id 406789, 412448, 413125, 422986)
--    was grouped under 5ban Graphics' Ultra Ball (v227762, 46 cards). Split into
--    its own artbox-pinned version v813578 (card_id 813578).
-- 2. Studio Bora Inc.'s 2D Poké Pad (ct_id 412550, 424268, 426436) was grouped
--    under Yuka Morii's clay Poké Pad (v813574), copying Yuka Morii via same_artwork
--    onto 412550 and 424268. Move those 3 printings to Studio Bora's v728656.
-- Run on the writer only (pg_is_in_recovery() = false). Idempotent.
-- Revert: scripts/sql-fixes/20261228_30th_celebration_yuka_morii_splits.revert.sql

begin;
set local lock_timeout = '5s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

create table if not exists public.version_artwork_split_20261228 (
  card_id bigint primary key,
  ct_id bigint not null,
  old_version text not null,
  new_version text not null,
  applied_at timestamptz not null default now()
);
create table if not exists public.version_artwork_split_20261228_sets (
  version text primary key,
  existed boolean not null,
  row jsonb,
  applied_at timestamptz not null default now()
);
create table if not exists public.version_artwork_split_20261228_artists (
  blueprint_id bigint primary key,
  row jsonb not null,
  applied_at timestamptz not null default now()
);

create temp table split (
  card_id bigint primary key,
  ct_id bigint not null,
  old_version text not null,
  new_version text not null,
  name text not null
) on commit drop;

insert into split values
  (813578, 406789, 'v227762', 'v813578', 'Ultra Ball'),
  (824896, 412448, 'v227762', 'v813578', 'Ultra Ball'),
  (826250, 413125, 'v227762', 'v813578', 'Ultra Ball'),
  (845972, 422986, 'v227762', 'v813578', 'Ultra Ball'),
  (825100, 412550, 'v813574', 'v728656', 'Poké Pad'),
  (848536, 424268, 'v813574', 'v728656', 'Poké Pad'),
  (852872, 426436, 'v813574', 'v728656', 'Poké Pad');

insert into public.version_artwork_split_20261228 (card_id, ct_id, old_version, new_version)
select s.card_id, s.ct_id, c.version, s.new_version
from split s
join public.marketplace_search_candidates c on c.card_id = s.card_id
on conflict (card_id) do nothing;

insert into public.version_artwork_split_20261228_sets (version, existed, row)
select v, (s.version is not null), case when s.version is not null then to_jsonb(s) else null end
from unnest(array['v227762', 'v728656', 'v813574', 'v813576', 'v813578']::text[]) v
left join public.pokoin_version_sets s on s.version = v
on conflict (version) do nothing;

insert into public.pokoin_version_sets (version, gameplay_name, member_count, source, updated_at, art_layout, art_layout_source)
values ('v813578', 'Ultra Ball', 4, 'artbox-pin', now(), 'window', 'agree:white_rules')
on conflict (version) do update
set source = 'artbox-pin',
    art_layout = coalesce(nullif(public.pokoin_version_sets.art_layout, ''), 'window'),
    updated_at = now();

-- Remove stale same_artwork artist rows that crossed an artwork split (412550, 424268).
with gone as (
  delete from public.marketplace_blueprint_artists a
  using split s
  where a.source = 'same_artwork'
    and a.blueprint_id = s.ct_id
  returning a.*
)
insert into public.version_artwork_split_20261228_artists (blueprint_id, row)
select blueprint_id, to_jsonb(gone) from gone
on conflict (blueprint_id) do nothing;

update public.marketplace_search_candidates c
set version = s.new_version
from split s
where c.card_id = s.card_id and c.version is distinct from s.new_version;

-- Clear stale artist/illustrator on the moved cards whose same_artwork row was deleted so copy_same_art_artists repopulates Studio Bora Inc.
update public.marketplace_search_candidates
set artist = '', illustrator = ''
where ct_id in (412550, 424268);

update public.pokoin_version_sets
set source = 'artbox-pin', updated_at = now()
where version in ('v813574', 'v813576', 'v813578') and source <> 'artbox-pin';

update public.pokoin_version_sets s
set member_count = (select count(*) from public.marketplace_search_candidates c where c.version = s.version),
    updated_at = now()
where s.version in ('v227762', 'v728656', 'v813574', 'v813576', 'v813578');

select public.marketplace_copy_same_art_artists(v)
from unnest(array['v227762', 'v728656', 'v813574', 'v813576', 'v813578']::text[]) v;

-- Sync denormalized artist/illustrator columns on marketplace_search_candidates from marketplace_blueprint_artists.
update public.marketplace_search_candidates c
set artist = a.artist,
    illustrator = a.artist
from public.marketplace_blueprint_artists a
where a.blueprint_id = c.ct_id
  and c.ct_id in (406789, 412448, 413125, 422986, 412550, 424268, 426436)
  and (c.artist is distinct from a.artist or c.illustrator is distinct from a.artist);

delete from public.marketplace_page_snapshots
where (kind = 'artist' and key in ('yuka-morii', '5ban-graphics', 'studio-bora-inc'))
   or (kind = 'set' and key in ('30th-celebration', '30th-celebration-jp', '30th-celebration-simplified-chinese', '30th-celebration-premium-deck-set', 'theme-deck-blisters-exclusives', 'league-promos', 'mega-gengar-ex-mega-dragonite-ex-mega-feraligatr-ex-special-deck-set'))
   or (kind = 'related' and key in ('813578', '824896', '826250', '845972', '825100', '848536', '852872', '813574', '813576'));

delete from public.marketplace_list_snapshots
where (kind = 'artist' and key in ('yuka-morii', '5ban-graphics', 'studio-bora-inc'))
   or (kind = 'set' and key in ('30th-celebration', '30th-celebration-jp', '30th-celebration-simplified-chinese', '30th-celebration-premium-deck-set', 'theme-deck-blisters-exclusives', 'league-promos', 'mega-gengar-ex-mega-dragonite-ex-mega-feraligatr-ex-special-deck-set'));

commit;
