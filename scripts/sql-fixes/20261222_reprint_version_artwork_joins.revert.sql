-- Revert of 20261222_reprint_version_artwork_joins.sql: puts every moved card back on its old key,
-- restores the touched pokoin_version_sets rows and deleted same_artwork illustrator rows.
-- Run on the writer only. Leaves the backup tables in place (drop them by hand).
begin;
set local lock_timeout = '5s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

delete from public.marketplace_blueprint_artists a
using public.marketplace_search_candidates c, public.version_artwork_join_20261222_sets t
where a.source = 'same_artwork' and c.ct_id = a.blueprint_id and c.version = t.version
  and a.matched_at >= (select min(applied_at) from public.version_artwork_join_20261222);

insert into public.marketplace_blueprint_artists
  (blueprint_id, ct_id, artist, illustrator, normalized_artist, source, source_card_id, source_url,
   confidence, match_reason, matched_at, raw_metadata, created_at, updated_at, artist_card_count)
select r.blueprint_id, r.ct_id, r.artist, r.illustrator, r.normalized_artist, r.source, r.source_card_id, r.source_url,
       r.confidence, r.match_reason, r.matched_at, r.raw_metadata, r.created_at, r.updated_at, r.artist_card_count
from public.version_artwork_join_20261222_artists b, jsonb_populate_record(null::public.marketplace_blueprint_artists, b.row) r
on conflict (blueprint_id) do nothing;

insert into public.pokoin_version_sets (version, gameplay_name, member_count, source, art_layout, art_layout_source)
select r.version, r.gameplay_name, r.member_count, r.source, r.art_layout, r.art_layout_source
from public.version_artwork_join_20261222_sets t, jsonb_populate_record(null::public.pokoin_version_sets, t.row) r
where t.existed
on conflict (version) do update
  set gameplay_name = excluded.gameplay_name, source = excluded.source,
      art_layout = excluded.art_layout, art_layout_source = excluded.art_layout_source, updated_at = now();

update public.marketplace_search_candidates c
set version = b.old_version
from public.version_artwork_join_20261222 b
where c.card_id = b.card_id and c.version = b.new_version;

update public.pokoin_version_sets s
set member_count = (select count(*) from public.marketplace_search_candidates c where c.version = s.version),
    updated_at = now()
where s.version in (select version from public.version_artwork_join_20261222_sets);

delete from public.pokoin_version_sets s
using public.version_artwork_join_20261222_sets t
where s.version = t.version and not t.existed
  and not exists (select 1 from public.marketplace_search_candidates c where c.version = s.version);

select public.marketplace_refresh_artwork_cluster_sort(array_agg(version)) from public.version_artwork_join_20261222_sets;

delete from public.marketplace_page_snapshots
where (kind = 'version' and key in (select version from public.version_artwork_join_20261222_sets))
   or (kind = 'artist'  and key = any(array['5ban-graphics', 'ayaka-yoshida', 'ikeda-saki', 'jiro-sasumo', 'kagemaru-himeno', 'keiji-kinebuchi', 'ken-sugimori', 'kirisaki', 'kodama', 'kyoko-umemoto', 'mahou', 'masakazu-fukuda', 'midori-harada', 'miki-tanaka', 'milky-isobe', 'mitsuhiro-arita', 'mizue', 'nagimiso', 'nakaoka', 'naoki-saito', 'pokemon-rumble', 'saki-hayashiro', 'satoma', 'shin-ichi-yoshikawa', 'shin-nagasawa', 'shizurow', 'taira-akitsu', 'takashi-yamaguchi', 'yukiko-baba']::text[]))
   or (kind = 'set'     and key = any(array['25th-anniversary-edition', '30th-celebration', '30th-celebration-jp', 'abyss-eye', 'adv-promos', 'aquapolis', 'base-expansion-pack', 'base-set', 'base-set-2', 'base-set-shadowless', 'battle-master-deck-tera-charizard-ex', 'black-collection', 'black-white', 'blastoise-battle-starter-deck', 'blue-sky-stream', 'breakpoint', 'burger-king-dp-promos-2008', 'burning-shadows', 'bw-black-star-promos', 'call-of-legends', 'celebrations', 'clash-of-the-blue-sky', 'collection-sun', 'cry-from-the-mysterious', 'cs4-5-final-flame-dance', 'csm1c-storming-emergence-abundant', 'csm1d-storming-emergence-gx-starter-deck', 'csma-arceus-dialga-palkia-gx-advanced-deck-building-gift-box', 'csmpac-battle-party-combo-grass-deck', 'csmpgc-battle-party-combo-darkness-deck', 'csv1-eternal-birth', 'csv9-stellar-crystal', 'csve1-battle-party-dream-together', 'csvh2-happy-combination-lucario-greninja-zamazenta-mabosstiff', 'csvh5c-happy-set-mewtwo-dragonite-camerupt-sinistcha', 'diamond-pearl', 'double-crisis', 'entry-pack', 'evolutions', 'evolutions-promos', 'evolving-skies', 'ex-battle-boost', 'ex-delta-species', 'ex-deoxys', 'ex-dragon', 'ex-dragon-frontiers', 'ex-emerald', 'ex-hidden-legends', 'ex-holon-phantoms', 'ex-power-keepers', 'ex-ruby-sapphire', 'ex-start-decks', 'ex-starter-set-quaxly-mimikyu-ex', 'ex-starter-set-sprigatito-lucario-ex', 'ex-unseen-forces', 'expansion-pack-20th-anniversary', 'expansion-pack-starter-pack', 'expansion-pack-starter-pack-no-rarity', 'expedition-base-set', 'facing-a-new-trial', 'feraligatr-constructed-starter-deck', 'for-position-only', 'forbidden-light-jp', 'fossil', 'generations', 'gift-box-mew-lucario', 'gx-battle-boost', 'gx-starter-decks', 'hail-blizzard', 'hanada-city-gym', 'high-class-pack-gx-ultra-shiny', 'holon-phantoms', 'intro-pack-bulbasaur', 'intro-pack-squirtle', 'latias-ex-half-deck', 'leafeon-expert-deck', 'league-promos', 'legendary-collection', 'legendary-treasures', 'legends-awakened', 'magma-gang-vs-aqua-gang-double-crisis', 'magmortar-battle-starter-deck', 'master-deck-build-box-ex', 'master-kit-sideboard', 'mcdonald-s-collection-2019', 'mcdonald-s-collection-2019-french', 'mcdonald-s-collection-25th-anniversary', 'melee-pok-mon-scramble', 'metagross-expert-deck', 'miscellaneous-promos', 'moonlit-pursuit', 'mystery-of-the-fossils', 'next-destinies', 'next-destinies-promos', 'night-wanderer', 'paldean-fates', 'pcg-promos', 'pitch-black', 'plasma-freeze', 'plasma-freeze-promos', 'play-pok-mon-prize-pack-series', 'play-promos', 'pok-mon-card-game-classic-blastoise-suicune-ex-deck', 'pok-mon-card-game-classic-charizard-ho-oh-ex-deck', 'pok-mon-card-game-classic-venusaur-lugia-ex-deck', 'pok-mon-rumble', 'pok-mon-tcg-classic-blastoise-suicune-ex-deck', 'pok-mon-tcg-classic-charizard-ho-oh-ex-deck', 'pok-mon-tcg-classic-venusaur-lugia-ex-deck', 'pok-mon-vs', 'pop-series-3', 'pop-series-5', 'prerelease-promos', 'professor-program', 'psycho-drive', 'rage-of-the-broken-heavens', 'retail-exclusive-promos', 'ruler-of-the-black-flame-deck-build-box', 'rulers-of-the-heavens', 'scarlet-ex', 'scarlet-violet', 'scarlet-violet-battle-academy', 'scarlet-violet-promos', 'shining-legends', 'shining-legends-promos', 'shiny-treasure-ex', 'shockwave-tyranitar-ex-constructed-standard-deck', 'shrouded-fable', 'sky-splitting-charisma', 'solgaleo-gx-lunala-gx-legendary-starter-set', 'space-time-creation', 'starter-deck-build-set-ancient-koraidon-ex', 'starter-pack', 'stellar-miracle-deck-build-box', 'stellar-tera-type-starter-set-sylveon-ex', 'strength-expansion-pack-shining-legends', 'sun-moon', 'sun-moon-starter-set', 'super-burst-impact', 'tag-team-gx-deck-build-box', 'tag-team-gx-premium-trainer-box', 'tag-team-gx-starter-sets', 'terastal-starter-set-skeledirge-ex', 'the-best-of-xy', 'the-town-on-no-map', 'theme-deck-blisters-exclusives', 'thunder-knuckle', 'thunderclap-spark', 'torterra-battle-starter-deck', 'trainer-battle-decks', 'ultra-sun', 'unleashed', 'unnumbered-promos', 'venusaur-charizard-blastoise-special-deck-set-ex', 'white-collection', 'wind-from-the-sea', 'world-champions-pack', 'world-championship-decks-2004', 'world-championship-decks-2005', 'world-championship-decks-2006', 'world-championship-decks-2007', 'world-championship-decks-2009', 'world-championship-decks-2010', 'world-championship-decks-2011', 'world-championship-decks-2012', 'world-championship-decks-2014', 'world-championship-decks-2015', 'world-championship-decks-2016', 'world-championship-decks-2017', 'world-championship-decks-2018', 'world-championship-decks-2023', 'world-championships-2023-yokohama-deck-pikachu']::text[]))
   or (kind = 'related' and key in (select card_id::text from public.version_artwork_join_20261222));

commit;
