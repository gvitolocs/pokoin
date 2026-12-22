-- Stamped/holo/WCD/JP-EN same-artwork reprint version joins (2026-12-22).
--
-- Triggered by Giuseppe reporting Manaphy Lv.20 (Diamond & Pearl 9/130 vs
-- Burger King DP Promos 2008 Reverse Holo 9/130) showing as two separate tiles
-- on Nakaoka's Artist Gallery: cosmos holo foil vs non-holo artbox + set stamp
-- split the 5 printings across v227910 (DP Holo + Space-Time Creation Holo)
-- and v285786 (Space-Time Creation Non-Holo + Entry Pack + Burger King 2008).
--
-- Full catalog audit of same-name + same-collector-number splits (n/m and
-- DPBP#n) visually verified on contact sheets (47 candidates reviewed; 40
-- exact-same-artwork groups confirmed, 7 distinct artworks / CT typos skipped).
-- Run on the writer only (pg_is_in_recovery() = false). Idempotent.
-- Revert: scripts/sql-fixes/20261222_reprint_version_artwork_joins.revert.sql
--
-- Decisions (48 emptied keys -> 40 receiving keys, 76 cards moved):
--   v224542 -> v224060: Alolan Ninetales 28/147 Cracked Ice Holo Theme Deck -> Burning Shadows
--   v621814 -> v237104: Arbok 35/165 For Position Only -> Expedition Base Set
--   v799640 -> v782802: Armarouge 012/084 Theme Deck Non-Holo -> Pitch Black
--   v230626 -> v220734: Boost Energy 145/147 EX/WCD reprints -> Aquapolis (window layout)
--   v255040 -> v254766: Bulbasaur 1/73 & 1/25 Holo Promos -> Shining Legends / McDonald's 25th
--   v237022 -> v243508: Charizard 11/108 Prerelease & STAFF -> Base Set / Evolutions (artbox-pin)
--   v231472 -> v231064: Charmander 98/97 City Championships -> EX Dragon Secret Rare
--   v799652 -> v782894: Chi-Yu 059/084 Theme Deck Non-Holo -> Pitch Black
--   v581128 -> v590046: Cresselia 071/064 Night Wanderer JP IR -> Shrouded Fable IR
--   v234428 -> v220722: Darkness Energy 93/109 League Holo/Winner -> Aquapolis / EX Ruby & Sapphire
--   v524994 -> v220722: Darkness Energy 93/109 League Winner Holo -> Aquapolis / EX Ruby & Sapphire
--   v624144 -> v251846: Diglett Lv.6 11/16 Melee! Pokemon Scramble JP -> Pokemon Rumble EN
--   v237064 -> v222486: Double Colorless Energy 90/108 Evolutions Int'l Champs -> Base Set / Evolutions (artbox-pin)
--   v237066 -> v222486: Double Colorless Energy 90/108 Evolutions STAFF Europe -> Base Set / Evolutions (artbox-pin)
--   v237070 -> v222486: Double Colorless Energy 90/108 Evolutions Champion Europe -> Base Set / Evolutions (artbox-pin)
--   v237078 -> v222486: Double Colorless Energy 90/108 Evolutions Champion Oceania -> Base Set / Evolutions (artbox-pin)
--   v237086 -> v222486: Double Colorless Energy 90/108 Evolutions Champion LatAm -> Base Set / Evolutions (artbox-pin)
--   v237094 -> v222486: Double Colorless Energy 90/108 Evolutions Champion NA -> Base Set / Evolutions (artbox-pin)
--   v637756 -> v332858: Dragonite V 191/203 WCD 2023 -> Evolving Skies Full-Art
--   v263244 -> v224910: Dual Ball 78/95 Unleashed / WCD 2012 -> Call of Legends
--   v631224 -> v220940: Espeon EX 52/122 WCD 2017 -> BREAKpoint
--   v220900 -> v282592: Greninja BREAK 41/122 BREAKpoint -> Rage of the Broken Heavens / WCD 2016
--   v222360 -> v236636: Kakuna 33/102 Base Set / Base Set 2 -> Base Set Shadowless / Evolutions
--   v223102 -> v223304: Klang 75/114 Black & White -> Black Collection / Cracked Ice Holo
--   v223306 -> v223106: Klinklang 76/114 Cracked Ice Holo -> Black & White / Black Collection
--   v799648 -> v782870: Koraidon 047/084 Theme Deck Non-Holo -> Pitch Black
--   v632364 -> v230758: Magneton 17/97 WCD 2004 Reed Weichler -> EX Dragon
--   v641508 -> v230758: Magneton 17/97 WCD 2004 Kevin Nguyen -> EX Dragon
--   v222312 -> v236752: Magneton 9/102 Base Set / Base Set 2 -> Base Set Shadowless / Evolutions
--   v285786 -> v227910: Manaphy Lv.20 9/130 & DPBP#529 Burger King / Non-Holo / Entry Pack -> Diamond & Pearl / Space-Time Creation Holo
--   v247932 -> v243716: Mewtwo ex 54/99 Next Destinies Promos -> Next Destinies / Celebrations
--   v254866 -> v246264: Pikachu 28/73 Shining Legends -> McDonald's 2019 / Theme Deck Holo (window layout)
--   v255046 -> v246264: Pikachu 28/73 General Mills Promo -> McDonald's 2019 / Theme Deck Holo (window layout)
--   v799642 -> v782818: Primarina 020/084 Theme Deck Non-Holo -> Pitch Black
--   v637074 -> v471576: Professor's Research - Professor Sada 189/198 WCD 2023 -> Scarlet & Violet
--   v247922 -> v247678: Raichu 40/99 Next Destinies Promos -> Next Destinies
--   v749606 -> v232742: Regirock ex 98/101 WCD 2006 -> EX Hidden Legends (artbox-pin)
--   v250298 -> v249908: Reshiram 17/116 Plasma Freeze Promos -> Plasma Freeze
--   v799638 -> v782942: Shadowy Darkness Energy 083/084 Theme Deck Non-Holo -> Pitch Black
--   v230670 -> v230306: Shedinja 14/107 Theme Deck Non-Holo -> EX Deoxys
--   v240136 -> v239314: Slowpoke 32/83 Toys R Us Promo -> Fossil / Generations
--   v305858 -> v221888: Snivy 5/25 McDonald's 25th Holo -> McDonald's 25th / BW01
--   v650882 -> v223022: Solosis 55/114 WCD 2011 -> Black & White
--   v228460 -> v622280: Team Aqua's Kyogre EX 6/34 Double Crisis EN -> Magma Gang VS Aqua Gang JP (has cutout)
--   v228478 -> v622298: Team Magma's Groudon EX 15/34 Double Crisis EN -> Magma Gang VS Aqua Gang JP (has cutout)
--   v228438 -> v228288: Turtwig Lv.10 103/130 Cosmos Holo Promo -> Diamond & Pearl / Burger King
--   v632102 -> v244542: Uxie LV.X 146/146 WCD 2009/2010 -> Legends Awakened
--   v248632 -> v248630: Vaporeon 6/17 POP Series 3 Holo Promo -> POP Series 3 Non-Holo

begin;
set local lock_timeout = '5s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

create table if not exists public.version_artwork_join_20261222 (
  card_id bigint primary key,
  ct_id bigint not null,
  old_version text not null,
  new_version text not null,
  applied_at timestamptz not null default now()
);
create table if not exists public.version_artwork_join_20261222_sets (
  version text primary key,
  existed boolean not null,
  row jsonb,
  applied_at timestamptz not null default now()
);
create table if not exists public.version_artwork_join_20261222_artists (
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
  (220900, 110450, 'v220900', 'v282592', 'Greninja BREAK'),
  (222312, 111156, 'v222312', 'v236752', 'Magneton'),
  (222360, 111180, 'v222360', 'v236636', 'Kakuna'),
  (222516, 111258, 'v222312', 'v236752', 'Magneton'),
  (222592, 111296, 'v222360', 'v236636', 'Kakuna'),
  (223102, 111551, 'v223102', 'v223304', 'Klang'),
  (223306, 111653, 'v223306', 'v223106', 'Klinklang'),
  (224542, 112271, 'v224542', 'v224060', 'Alolan Ninetales'),
  (228438, 114219, 'v228438', 'v228288', 'Turtwig Lv.10'),
  (228460, 114230, 'v228460', 'v622280', 'Team Aqua''s Kyogre EX'),
  (228478, 114239, 'v228478', 'v622298', 'Team Magma''s Groudon EX'),
  (230626, 115313, 'v230626', 'v220734', 'Boost Energy'),
  (230670, 115335, 'v230670', 'v230306', 'Shedinja'),
  (231416, 115708, 'v230626', 'v220734', 'Boost Energy'),
  (231472, 115736, 'v231472', 'v231064', 'Charmander'),
  (234428, 117214, 'v234428', 'v220722', 'Darkness Energy'),
  (234430, 117215, 'v234428', 'v220722', 'Darkness Energy'),
  (236134, 118067, 'v230626', 'v220734', 'Boost Energy'),
  (237022, 118511, 'v237022', 'v243508', 'Charizard'),
  (237024, 118512, 'v237022', 'v243508', 'Charizard'),
  (237064, 118532, 'v237064', 'v222486', 'Double Colorless Energy'),
  (237066, 118533, 'v237066', 'v222486', 'Double Colorless Energy'),
  (237070, 118535, 'v237070', 'v222486', 'Double Colorless Energy'),
  (237078, 118539, 'v237078', 'v222486', 'Double Colorless Energy'),
  (237080, 118540, 'v237064', 'v222486', 'Double Colorless Energy'),
  (237086, 118543, 'v237086', 'v222486', 'Double Colorless Energy'),
  (237094, 118547, 'v237094', 'v222486', 'Double Colorless Energy'),
  (240136, 120068, 'v240136', 'v239314', 'Slowpoke'),
  (243264, 121632, 'v222360', 'v236636', 'Kakuna'),
  (247922, 123961, 'v247922', 'v247678', 'Raichu'),
  (247932, 123966, 'v247932', 'v243716', 'Mewtwo ex'),
  (248632, 124316, 'v248632', 'v248630', 'Vaporeon'),
  (248728, 124364, 'v230626', 'v220734', 'Boost Energy'),
  (250298, 125149, 'v250298', 'v249908', 'Reshiram'),
  (254866, 127433, 'v254866', 'v246264', 'Pikachu'),
  (255040, 127520, 'v255040', 'v254766', 'Bulbasaur'),
  (255046, 127523, 'v255046', 'v246264', 'Pikachu'),
  (263244, 131622, 'v263244', 'v224910', 'Dual Ball'),
  (272898, 136449, 'v230626', 'v220734', 'Boost Energy'),
  (284860, 142430, 'v254866', 'v246264', 'Pikachu'),
  (285786, 142893, 'v285786', 'v227910', 'Manaphy Lv.20'),
  (305850, 152925, 'v255040', 'v254766', 'Bulbasaur'),
  (305858, 152929, 'v305858', 'v221888', 'Snivy'),
  (405922, 202961, 'v230626', 'v220734', 'Boost Energy'),
  (524994, 262497, 'v524994', 'v220722', 'Darkness Energy'),
  (529476, 264738, 'v285786', 'v227910', 'Manaphy Lv.20'),
  (568200, 284100, 'v254866', 'v246264', 'Pikachu'),
  (581128, 290564, 'v581128', 'v590046', 'Cresselia'),
  (605430, 302715, 'v230626', 'v220734', 'Boost Energy'),
  (621814, 310907, 'v621814', 'v237104', 'Arbok'),
  (624144, 312072, 'v624144', 'v251846', 'Diglett Lv.6'),
  (624182, 312091, 'v263244', 'v224910', 'Dual Ball'),
  (624230, 312115, 'v263244', 'v224910', 'Dual Ball'),
  (624262, 312131, 'v263244', 'v224910', 'Dual Ball'),
  (629240, 314620, 'v230626', 'v220734', 'Boost Energy'),
  (631224, 315612, 'v631224', 'v220940', 'Espeon ex'),
  (632102, 316051, 'v632102', 'v244542', 'Uxie Lv.X'),
  (632364, 316182, 'v632364', 'v230758', 'Magneton'),
  (635042, 317521, 'v632102', 'v244542', 'Uxie Lv.X'),
  (637074, 318537, 'v637074', 'v471576', 'Professor''s Research - Professor Sada'),
  (637756, 318878, 'v637756', 'v332858', 'Dragonite V'),
  (641492, 320746, 'v230626', 'v220734', 'Boost Energy'),
  (641508, 320754, 'v641508', 'v230758', 'Magneton'),
  (650882, 325441, 'v650882', 'v223022', 'Solosis'),
  (653482, 326741, 'v263244', 'v224910', 'Dual Ball'),
  (749606, 374803, 'v749606', 'v232742', 'Regirock ex'),
  (755884, 377942, 'v285786', 'v227910', 'Manaphy Lv.20'),
  (766266, 383133, 'v254866', 'v246264', 'Pikachu'),
  (799638, 399819, 'v799638', 'v782942', 'Shadowy Darkness Energy'),
  (799640, 399820, 'v799640', 'v782802', 'Armarouge'),
  (799642, 399821, 'v799642', 'v782818', 'Primarina'),
  (799648, 399824, 'v799648', 'v782870', 'Koraidon'),
  (799652, 399826, 'v799652', 'v782894', 'Chi-Yu'),
  (826398, 413199, 'v220900', 'v282592', 'Greninja BREAK'),
  (853588, 426794, 'v254866', 'v246264', 'Pikachu'),
  (853668, 426834, 'v254866', 'v246264', 'Pikachu');

do $$ begin
  if exists (select 1 from split s left join public.marketplace_search_candidates c using (card_id)
             where c.card_id is null or c.ct_id <> s.ct_id or c.version not in (s.old_version, s.new_version)) then
    raise exception 'reprint_version_artwork_joins_20261222: catalog moved since review (card or version changed)';
  end if;
end $$;

-- Backups (first run only).
insert into public.version_artwork_join_20261222_sets (version, existed, row)
select t.version, s.version is not null, to_jsonb(s)
from unnest(array['v220722', 'v220734', 'v220900', 'v220940', 'v221888', 'v222312', 'v222360', 'v222486', 'v223022', 'v223102', 'v223106', 'v223304', 'v223306', 'v224060', 'v224542', 'v224910', 'v227910', 'v228288', 'v228438', 'v228460', 'v228478', 'v230306', 'v230626', 'v230670', 'v230758', 'v231064', 'v231472', 'v232742', 'v234428', 'v236636', 'v236752', 'v237022', 'v237064', 'v237066', 'v237070', 'v237078', 'v237086', 'v237094', 'v237104', 'v239314', 'v240136', 'v243508', 'v243716', 'v244542', 'v246264', 'v247678', 'v247922', 'v247932', 'v248630', 'v248632', 'v249908', 'v250298', 'v251846', 'v254766', 'v254866', 'v255040', 'v255046', 'v263244', 'v282592', 'v285786', 'v305858', 'v332858', 'v471576', 'v524994', 'v581128', 'v590046', 'v621814', 'v622280', 'v622298', 'v624144', 'v631224', 'v632102', 'v632364', 'v637074', 'v637756', 'v641508', 'v650882', 'v749606', 'v782802', 'v782818', 'v782870', 'v782894', 'v782942', 'v799638', 'v799640', 'v799642', 'v799648', 'v799652']::text[]) as t(version)
left join public.pokoin_version_sets s on s.version = t.version
on conflict (version) do nothing;

insert into public.version_artwork_join_20261222 (card_id, ct_id, old_version, new_version)
select card_id, ct_id, old_version, new_version from split
on conflict (card_id) do nothing;

-- Preserve non-empty art_layout from an emptied key onto a receiving key whose art_layout was empty
-- (e.g. Kakuna v222360 window -> v236636).
update public.pokoin_version_sets dst
set art_layout = src.art_layout,
    art_layout_source = src.art_layout_source,
    updated_at = now()
from (
  select distinct on (s.new_version) s.new_version, o.art_layout, o.art_layout_source
  from split s
  join public.pokoin_version_sets o on o.version = s.old_version
  where coalesce(o.art_layout, '') <> ''
  order by s.new_version, o.version
) src
where dst.version = src.new_version
  and coalesce(dst.art_layout, '') = '';

-- Illustrator copies whose donor ends up on the other side of a move.
with gone as (
  delete from public.marketplace_blueprint_artists a
  using public.marketplace_search_candidates c
  where a.source = 'same_artwork'
    and c.ct_id = a.blueprint_id
    and c.version = any(array['v220722', 'v220734', 'v220900', 'v220940', 'v221888', 'v222312', 'v222360', 'v222486', 'v223022', 'v223102', 'v223106', 'v223304', 'v223306', 'v224060', 'v224542', 'v224910', 'v227910', 'v228288', 'v228438', 'v228460', 'v228478', 'v230306', 'v230626', 'v230670', 'v230758', 'v231064', 'v231472', 'v232742', 'v234428', 'v236636', 'v236752', 'v237022', 'v237064', 'v237066', 'v237070', 'v237078', 'v237086', 'v237094', 'v237104', 'v239314', 'v240136', 'v243508', 'v243716', 'v244542', 'v246264', 'v247678', 'v247922', 'v247932', 'v248630', 'v248632', 'v249908', 'v250298', 'v251846', 'v254766', 'v254866', 'v255040', 'v255046', 'v263244', 'v282592', 'v285786', 'v305858', 'v332858', 'v471576', 'v524994', 'v581128', 'v590046', 'v621814', 'v622280', 'v622298', 'v624144', 'v631224', 'v632102', 'v632364', 'v637074', 'v637756', 'v641508', 'v650882', 'v749606', 'v782802', 'v782818', 'v782870', 'v782894', 'v782942', 'v799638', 'v799640', 'v799642', 'v799648', 'v799652']::text[])
    and (c.card_id in (select card_id from split)
         or (a.raw_metadata->>'donor_blueprint_id')::bigint in (select ct_id from split))
    and coalesce((select coalesce(s.new_version, d.version)
                  from public.marketplace_search_candidates d
                  left join split s on s.card_id = d.card_id
                  where d.ct_id = (a.raw_metadata->>'donor_blueprint_id')::bigint), '')
        is distinct from coalesce((select new_version from split s where s.card_id = c.card_id), c.version)
  returning a.*
)
insert into public.version_artwork_join_20261222_artists (blueprint_id, row)
select blueprint_id, to_jsonb(gone) from gone
on conflict (blueprint_id) do nothing;

update public.marketplace_search_candidates c
set version = s.new_version
from split s
where c.card_id = s.card_id and c.version is distinct from s.new_version;

-- Pin receiving keys so future CLIP --all passes keep these visually verified joins intact.
update public.pokoin_version_sets
set source = 'artbox-pin', updated_at = now()
where version = any(array['v220722', 'v220734', 'v220940', 'v221888', 'v222486', 'v223022', 'v223106', 'v223304', 'v224060', 'v224910', 'v227910', 'v228288', 'v230306', 'v230758', 'v231064', 'v232742', 'v236636', 'v236752', 'v237104', 'v239314', 'v243508', 'v243716', 'v244542', 'v246264', 'v247678', 'v248630', 'v249908', 'v251846', 'v254766', 'v282592', 'v332858', 'v471576', 'v590046', 'v622280', 'v622298', 'v782802', 'v782818', 'v782870', 'v782894', 'v782942']::text[]) and source <> 'artbox-pin';

update public.pokoin_version_sets s
set member_count = (select count(*) from public.marketplace_search_candidates c where c.version = s.version),
    updated_at = now()
where s.version = any(array['v220722', 'v220734', 'v220900', 'v220940', 'v221888', 'v222312', 'v222360', 'v222486', 'v223022', 'v223102', 'v223106', 'v223304', 'v223306', 'v224060', 'v224542', 'v224910', 'v227910', 'v228288', 'v228438', 'v228460', 'v228478', 'v230306', 'v230626', 'v230670', 'v230758', 'v231064', 'v231472', 'v232742', 'v234428', 'v236636', 'v236752', 'v237022', 'v237064', 'v237066', 'v237070', 'v237078', 'v237086', 'v237094', 'v237104', 'v239314', 'v240136', 'v243508', 'v243716', 'v244542', 'v246264', 'v247678', 'v247922', 'v247932', 'v248630', 'v248632', 'v249908', 'v250298', 'v251846', 'v254766', 'v254866', 'v255040', 'v255046', 'v263244', 'v282592', 'v285786', 'v305858', 'v332858', 'v471576', 'v524994', 'v581128', 'v590046', 'v621814', 'v622280', 'v622298', 'v624144', 'v631224', 'v632102', 'v632364', 'v637074', 'v637756', 'v641508', 'v650882', 'v749606', 'v782802', 'v782818', 'v782870', 'v782894', 'v782942', 'v799638', 'v799640', 'v799642', 'v799648', 'v799652']::text[]);

select public.marketplace_copy_same_art_artists(v) from unnest(array['v220722', 'v220734', 'v220900', 'v220940', 'v221888', 'v222312', 'v222360', 'v222486', 'v223022', 'v223102', 'v223106', 'v223304', 'v223306', 'v224060', 'v224542', 'v224910', 'v227910', 'v228288', 'v228438', 'v228460', 'v228478', 'v230306', 'v230626', 'v230670', 'v230758', 'v231064', 'v231472', 'v232742', 'v234428', 'v236636', 'v236752', 'v237022', 'v237064', 'v237066', 'v237070', 'v237078', 'v237086', 'v237094', 'v237104', 'v239314', 'v240136', 'v243508', 'v243716', 'v244542', 'v246264', 'v247678', 'v247922', 'v247932', 'v248630', 'v248632', 'v249908', 'v250298', 'v251846', 'v254766', 'v254866', 'v255040', 'v255046', 'v263244', 'v282592', 'v285786', 'v305858', 'v332858', 'v471576', 'v524994', 'v581128', 'v590046', 'v621814', 'v622280', 'v622298', 'v624144', 'v631224', 'v632102', 'v632364', 'v637074', 'v637756', 'v641508', 'v650882', 'v749606', 'v782802', 'v782818', 'v782870', 'v782894', 'v782942', 'v799638', 'v799640', 'v799642', 'v799648', 'v799652']::text[]) as v;
select public.marketplace_refresh_artwork_cluster_sort(array['v220722', 'v220734', 'v220900', 'v220940', 'v221888', 'v222312', 'v222360', 'v222486', 'v223022', 'v223102', 'v223106', 'v223304', 'v223306', 'v224060', 'v224542', 'v224910', 'v227910', 'v228288', 'v228438', 'v228460', 'v228478', 'v230306', 'v230626', 'v230670', 'v230758', 'v231064', 'v231472', 'v232742', 'v234428', 'v236636', 'v236752', 'v237022', 'v237064', 'v237066', 'v237070', 'v237078', 'v237086', 'v237094', 'v237104', 'v239314', 'v240136', 'v243508', 'v243716', 'v244542', 'v246264', 'v247678', 'v247922', 'v247932', 'v248630', 'v248632', 'v249908', 'v250298', 'v251846', 'v254766', 'v254866', 'v255040', 'v255046', 'v263244', 'v282592', 'v285786', 'v305858', 'v332858', 'v471576', 'v524994', 'v581128', 'v590046', 'v621814', 'v622280', 'v622298', 'v624144', 'v631224', 'v632102', 'v632364', 'v637074', 'v637756', 'v641508', 'v650882', 'v749606', 'v782802', 'v782818', 'v782870', 'v782894', 'v782942', 'v799638', 'v799640', 'v799642', 'v799648', 'v799652']::text[]);

-- Propagate unified art_layout onto joined candidates missing one.
with vl as (
  select version, min(art_layout) as layout
  from public.marketplace_search_candidates
  where item_kind = 'single' and product_type = 'card'
    and version = any(array['v220722', 'v220734', 'v220940', 'v221888', 'v222486', 'v223022', 'v223106', 'v223304', 'v224060', 'v224910', 'v227910', 'v228288', 'v230306', 'v230758', 'v231064', 'v232742', 'v236636', 'v236752', 'v237104', 'v239314', 'v243508', 'v243716', 'v244542', 'v246264', 'v247678', 'v248630', 'v249908', 'v251846', 'v254766', 'v282592', 'v332858', 'v471576', 'v590046', 'v622280', 'v622298', 'v782802', 'v782818', 'v782870', 'v782894', 'v782942']::text[])
    and coalesce(art_layout, '') <> ''
  group by version
  having count(distinct art_layout) = 1
)
update public.marketplace_search_candidates c
set art_layout = vl.layout
from vl
where c.version = vl.version
  and c.item_kind = 'single' and c.product_type = 'card'
  and coalesce(c.art_layout, '') = '';

-- Invalidate version, artist, set, and related page snapshots so live desks update immediately.
delete from public.marketplace_page_snapshots
where (kind = 'version' and key = any(array['v220722', 'v220734', 'v220900', 'v220940', 'v221888', 'v222312', 'v222360', 'v222486', 'v223022', 'v223102', 'v223106', 'v223304', 'v223306', 'v224060', 'v224542', 'v224910', 'v227910', 'v228288', 'v228438', 'v228460', 'v228478', 'v230306', 'v230626', 'v230670', 'v230758', 'v231064', 'v231472', 'v232742', 'v234428', 'v236636', 'v236752', 'v237022', 'v237064', 'v237066', 'v237070', 'v237078', 'v237086', 'v237094', 'v237104', 'v239314', 'v240136', 'v243508', 'v243716', 'v244542', 'v246264', 'v247678', 'v247922', 'v247932', 'v248630', 'v248632', 'v249908', 'v250298', 'v251846', 'v254766', 'v254866', 'v255040', 'v255046', 'v263244', 'v282592', 'v285786', 'v305858', 'v332858', 'v471576', 'v524994', 'v581128', 'v590046', 'v621814', 'v622280', 'v622298', 'v624144', 'v631224', 'v632102', 'v632364', 'v637074', 'v637756', 'v641508', 'v650882', 'v749606', 'v782802', 'v782818', 'v782870', 'v782894', 'v782942', 'v799638', 'v799640', 'v799642', 'v799648', 'v799652']::text[]))
   or (kind = 'artist'  and key = any(array['5ban-graphics', 'ayaka-yoshida', 'ikeda-saki', 'jiro-sasumo', 'kagemaru-himeno', 'keiji-kinebuchi', 'ken-sugimori', 'kirisaki', 'kodama', 'kyoko-umemoto', 'mahou', 'masakazu-fukuda', 'midori-harada', 'miki-tanaka', 'milky-isobe', 'mitsuhiro-arita', 'mizue', 'nagimiso', 'nakaoka', 'naoki-saito', 'pokemon-rumble', 'saki-hayashiro', 'satoma', 'shin-ichi-yoshikawa', 'shin-nagasawa', 'shizurow', 'taira-akitsu', 'takashi-yamaguchi', 'yukiko-baba']::text[]))
   or (kind = 'set'     and key = any(array['25th-anniversary-edition', '30th-celebration', '30th-celebration-jp', 'abyss-eye', 'adv-promos', 'aquapolis', 'base-expansion-pack', 'base-set', 'base-set-2', 'base-set-shadowless', 'battle-master-deck-tera-charizard-ex', 'black-collection', 'black-white', 'blastoise-battle-starter-deck', 'blue-sky-stream', 'breakpoint', 'burger-king-dp-promos-2008', 'burning-shadows', 'bw-black-star-promos', 'call-of-legends', 'celebrations', 'clash-of-the-blue-sky', 'collection-sun', 'cry-from-the-mysterious', 'cs4-5-final-flame-dance', 'csm1c-storming-emergence-abundant', 'csm1d-storming-emergence-gx-starter-deck', 'csma-arceus-dialga-palkia-gx-advanced-deck-building-gift-box', 'csmpac-battle-party-combo-grass-deck', 'csmpgc-battle-party-combo-darkness-deck', 'csv1-eternal-birth', 'csv9-stellar-crystal', 'csve1-battle-party-dream-together', 'csvh2-happy-combination-lucario-greninja-zamazenta-mabosstiff', 'csvh5c-happy-set-mewtwo-dragonite-camerupt-sinistcha', 'diamond-pearl', 'double-crisis', 'entry-pack', 'evolutions', 'evolutions-promos', 'evolving-skies', 'ex-battle-boost', 'ex-delta-species', 'ex-deoxys', 'ex-dragon', 'ex-dragon-frontiers', 'ex-emerald', 'ex-hidden-legends', 'ex-holon-phantoms', 'ex-power-keepers', 'ex-ruby-sapphire', 'ex-start-decks', 'ex-starter-set-quaxly-mimikyu-ex', 'ex-starter-set-sprigatito-lucario-ex', 'ex-unseen-forces', 'expansion-pack-20th-anniversary', 'expansion-pack-starter-pack', 'expansion-pack-starter-pack-no-rarity', 'expedition-base-set', 'facing-a-new-trial', 'feraligatr-constructed-starter-deck', 'for-position-only', 'forbidden-light-jp', 'fossil', 'generations', 'gift-box-mew-lucario', 'gx-battle-boost', 'gx-starter-decks', 'hail-blizzard', 'hanada-city-gym', 'high-class-pack-gx-ultra-shiny', 'holon-phantoms', 'intro-pack-bulbasaur', 'intro-pack-squirtle', 'latias-ex-half-deck', 'leafeon-expert-deck', 'league-promos', 'legendary-collection', 'legendary-treasures', 'legends-awakened', 'magma-gang-vs-aqua-gang-double-crisis', 'magmortar-battle-starter-deck', 'master-deck-build-box-ex', 'master-kit-sideboard', 'mcdonald-s-collection-2019', 'mcdonald-s-collection-2019-french', 'mcdonald-s-collection-25th-anniversary', 'melee-pok-mon-scramble', 'metagross-expert-deck', 'miscellaneous-promos', 'moonlit-pursuit', 'mystery-of-the-fossils', 'next-destinies', 'next-destinies-promos', 'night-wanderer', 'paldean-fates', 'pcg-promos', 'pitch-black', 'plasma-freeze', 'plasma-freeze-promos', 'play-pok-mon-prize-pack-series', 'play-promos', 'pok-mon-card-game-classic-blastoise-suicune-ex-deck', 'pok-mon-card-game-classic-charizard-ho-oh-ex-deck', 'pok-mon-card-game-classic-venusaur-lugia-ex-deck', 'pok-mon-rumble', 'pok-mon-tcg-classic-blastoise-suicune-ex-deck', 'pok-mon-tcg-classic-charizard-ho-oh-ex-deck', 'pok-mon-tcg-classic-venusaur-lugia-ex-deck', 'pok-mon-vs', 'pop-series-3', 'pop-series-5', 'prerelease-promos', 'professor-program', 'psycho-drive', 'rage-of-the-broken-heavens', 'retail-exclusive-promos', 'ruler-of-the-black-flame-deck-build-box', 'rulers-of-the-heavens', 'scarlet-ex', 'scarlet-violet', 'scarlet-violet-battle-academy', 'scarlet-violet-promos', 'shining-legends', 'shining-legends-promos', 'shiny-treasure-ex', 'shockwave-tyranitar-ex-constructed-standard-deck', 'shrouded-fable', 'sky-splitting-charisma', 'solgaleo-gx-lunala-gx-legendary-starter-set', 'space-time-creation', 'starter-deck-build-set-ancient-koraidon-ex', 'starter-pack', 'stellar-miracle-deck-build-box', 'stellar-tera-type-starter-set-sylveon-ex', 'strength-expansion-pack-shining-legends', 'sun-moon', 'sun-moon-starter-set', 'super-burst-impact', 'tag-team-gx-deck-build-box', 'tag-team-gx-premium-trainer-box', 'tag-team-gx-starter-sets', 'terastal-starter-set-skeledirge-ex', 'the-best-of-xy', 'the-town-on-no-map', 'theme-deck-blisters-exclusives', 'thunder-knuckle', 'thunderclap-spark', 'torterra-battle-starter-deck', 'trainer-battle-decks', 'ultra-sun', 'unleashed', 'unnumbered-promos', 'venusaur-charizard-blastoise-special-deck-set-ex', 'white-collection', 'wind-from-the-sea', 'world-champions-pack', 'world-championship-decks-2004', 'world-championship-decks-2005', 'world-championship-decks-2006', 'world-championship-decks-2007', 'world-championship-decks-2009', 'world-championship-decks-2010', 'world-championship-decks-2011', 'world-championship-decks-2012', 'world-championship-decks-2014', 'world-championship-decks-2015', 'world-championship-decks-2016', 'world-championship-decks-2017', 'world-championship-decks-2018', 'world-championship-decks-2023', 'world-championships-2023-yokohama-deck-pikachu']::text[]))
   or (kind = 'related' and key = any(array['220900', '222312', '222360', '222516', '222592', '223102', '223306', '224542', '228438', '228460', '228478', '230626', '230670', '231416', '231472', '234428', '234430', '236134', '237022', '237024', '237064', '237066', '237070', '237078', '237080', '237086', '237094', '240136', '243264', '247922', '247932', '248632', '248728', '250298', '254866', '255040', '255046', '263244', '272898', '284860', '285786', '305850', '305858', '405922', '524994', '529476', '568200', '581128', '605430', '621814', '624144', '624182', '624230', '624262', '629240', '631224', '632102', '632364', '635042', '637074', '637756', '641492', '641508', '650882', '653482', '749606', '755884', '766266', '799638', '799640', '799642', '799648', '799652', '826398', '853588', '853668']::text[]));

commit;
