-- scripts/sql/160_copy_same_art_artists_trainers.sql
-- db: writer
-- phase: expand
--
-- Allow Trainer, Item, Supporter, and Stadium cards (pokedex_num IS NULL) to inherit
-- their illustrator from same-artwork cross-language siblings in marketplace_copy_same_art_artists().
-- Still excludes Basic Energy cards via marketplace_is_energy_name(c.name) and requires
-- a single unambiguous normalized_artist and normalized card name per version cluster.
--
-- Undo: scripts/sql-reverts/160_copy_same_art_artists_trainers.revert.sql

begin;
set local lock_timeout = '5s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

create or replace function public.marketplace_copy_same_art_artists(p_version text default null::text)
 returns integer
 language plpgsql
 security definer
 set search_path to 'public'
as $function$
declare
  inserted_count integer := 0;
begin
  with donors as (
    select
      c.version,
      min(artist.artist) as artist,
      min(artist.illustrator) as illustrator,
      min(artist.normalized_artist) as normalized_artist,
      min(artist.blueprint_id) as donor_blueprint_id,
      min(artist.source) as donor_source,
      min(artist.confidence) as confidence
    from public.marketplace_search_candidates c
    join public.marketplace_blueprint_artists artist
      on artist.card_id = c.card_id
    where c.item_kind = 'single'
      and c.product_type = 'card'
      and coalesce(c.version, '') <> ''
      and (p_version is null or c.version = p_version)
      and not public.marketplace_is_energy_name(c.name)
      and coalesce(artist.normalized_artist, '') <> ''
    group by c.version
    having count(distinct artist.normalized_artist) = 1
  ),
  named as (
    select c.version
    from public.marketplace_search_candidates c
    where c.item_kind = 'single'
      and c.product_type = 'card'
      and coalesce(c.version, '') <> ''
      and (p_version is null or c.version = p_version)
      and not public.marketplace_is_energy_name(c.name)
    group by c.version
    having count(distinct public.marketplace_search_normalize(c.name)) = 1
  )
  insert into public.marketplace_blueprint_artists (
    blueprint_id,
    ct_id,
    artist,
    illustrator,
    normalized_artist,
    source,
    source_card_id,
    confidence,
    match_reason,
    raw_metadata
  )
  select
    c.ct_id,
    c.ct_id,
    d.artist,
    d.illustrator,
    d.normalized_artist,
    'same_artwork',
    d.donor_blueprint_id::text,
    least(coalesce(d.confidence, 0.9), 0.95),
    'clip_version_set',
    jsonb_build_object(
      'version', c.version,
      'donor_blueprint_id', d.donor_blueprint_id,
      'donor_source', d.donor_source
    )
  from public.marketplace_search_candidates c
  join donors d on d.version = c.version
  join named n on n.version = c.version
  join public.pokoin_pokemon_blueprints b on b.id = c.ct_id
  left join public.marketplace_blueprint_artists existing
    on existing.blueprint_id = c.ct_id
  where existing.blueprint_id is null
    and c.item_kind = 'single'
    and c.product_type = 'card'
    and not public.marketplace_is_energy_name(c.name)
  on conflict (blueprint_id) do nothing;

  get diagnostics inserted_count = row_count;
  return inserted_count;
end;
$function$;

commit;
