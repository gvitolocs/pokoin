-- Revert 20261228_30th_celebration_yuka_morii_splits.sql.
begin;
set local lock_timeout = '5s';
do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

update public.marketplace_search_candidates c
set version = b.old_version
from public.version_artwork_split_20261228 b
where c.card_id = b.card_id;

delete from public.marketplace_blueprint_artists
where blueprint_id in (select ct_id from public.version_artwork_split_20261228)
  and source = 'same_artwork';

insert into public.marketplace_blueprint_artists
select (jsonb_populate_record(null::public.marketplace_blueprint_artists, row)).*
from public.version_artwork_split_20261228_artists
on conflict (blueprint_id) do nothing;

delete from public.pokoin_version_sets s
using public.version_artwork_split_20261228_sets b
where s.version = b.version and not b.existed;

update public.pokoin_version_sets s
set member_count = (b.row->>'member_count')::int,
    source = b.row->>'source',
    updated_at = now()
from public.version_artwork_split_20261228_sets b
where s.version = b.version and b.existed;

commit;
