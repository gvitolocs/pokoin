-- scripts/sql/158_overnumbered_search_labels.sql
-- db: writer
-- phase: expand
--
-- Add searchable labels ("overnumbered", "showcase", "secret", and "signature"
-- for signed Riftbound overnumbered cards) to marketplace_search_candidates.search_text
-- via a BEFORE INSERT OR UPDATE trigger so both existing rows and every future
-- catalog import match queries like "overnumbered", "showcase", "secret", or
-- "overnumbered jinx".
--
-- Apply on writer for pokoin_marketplace and satellite game DBs (pokoin_riftbound,
-- pokoin_lorcana, pokoin_magic, pokoin_star_wars, pokoin_vanguard, etc.):
--   docker exec -i pokoin-marketplace-postgres-15t \
--     psql -U pokoin_marketplace -d <db> -v ON_ERROR_STOP=1 \
--     < scripts/sql/158_overnumbered_search_labels.sql
--
-- Undo: scripts/sql-reverts/158_overnumbered_search_labels.revert.sql

begin;
set local lock_timeout = '5s';

create or replace function public.marketplace_is_overnumbered_number(p_card_number text)
returns boolean
language sql
immutable
as $$
  select case
    when m is not null
     and length(m[1]) <= 9
     and length(m[2]) <= 9
     and m[2]::bigint > 0
     and m[1]::bigint > m[2]::bigint
    then true
    else false
  end
  from (
    select regexp_match(coalesce(p_card_number, ''), '([0-9]+)/([0-9]+)') as m
  ) s
$$;

create or replace function public.marketplace_overnumbered_search_labels(
  p_rarity text,
  p_card_number text,
  p_product_variant text,
  p_item_kind text
)
returns text
language sql
stable
as $$
  with norm as (
    select
      coalesce(nullif(trim(p_item_kind), ''), 'single') as item_kind,
      lower(trim(coalesce(p_rarity, ''))) as r,
      lower(trim(coalesce(p_card_number, ''))) as n,
      lower(trim(coalesce(p_product_variant, ''))) as v,
      current_database() as db,
      public.marketplace_is_overnumbered_number(p_card_number) as num_over
  )
  select case
    when item_kind <> 'single' then ''
    when db = 'pokoin_riftbound' and (
      r in ('showcase', 'ultimate')
      or v ~ '(showcase|overnum|ultimate|special alt|heartsteel|crystal rose)'
      or n ~ '^sp[0-9]'
      or n ~ '^[0-9]+c?s$'
      or num_over
    ) then
      case
        when v ~ 'signed' or n ~ '^[0-9]+c?s$'
          then 'overnumbered showcase secret signature'
        else 'overnumbered showcase secret'
      end
    when r = 'showcase' or v ~ '\mshowcase\M' then
      'overnumbered showcase secret'
    when num_over
      or r = 'enchanted'
      or (db = 'pokoin_marketplace' and (r ~ '\msecret\M' or n ~ '\msecret\M'))
    then
      'overnumbered secret'
    else ''
  end
  from norm
$$;

create or replace function public.marketplace_append_search_labels(
  p_search_text text,
  p_labels text
)
returns text
language sql
immutable
as $$
  select case
    when coalesce(trim(p_labels), '') = '' then coalesce(p_search_text, '')
    else trim(both ' ' from concat_ws(
      ' ',
      nullif(trim(coalesce(p_search_text, '')), ''),
      (
        select string_agg(tok, ' ' order by ord)
        from unnest(regexp_split_to_array(lower(trim(p_labels)), '\s+') ) with ordinality as t(tok, ord)
        where tok <> ''
          and coalesce(p_search_text, '') !~* ('\m' || tok || '\M')
      )
    ))
  end
$$;

create or replace function public.marketplace_search_candidates_apply_search_labels()
returns trigger
language plpgsql
as $$
declare
  v_labels text;
begin
  v_labels := public.marketplace_overnumbered_search_labels(
    new.rarity,
    new.card_number,
    new.product_variant,
    new.item_kind
  );
  if v_labels <> '' then
    new.search_text := public.marketplace_append_search_labels(new.search_text, v_labels);
  end if;
  return new;
end;
$$;

drop trigger if exists marketplace_search_candidates_apply_search_labels
  on public.marketplace_search_candidates;
create trigger marketplace_search_candidates_apply_search_labels
before insert or update of search_text, rarity, card_number, product_variant, item_kind
on public.marketplace_search_candidates
for each row
execute function public.marketplace_search_candidates_apply_search_labels();

update public.marketplace_search_candidates
set search_text = public.marketplace_append_search_labels(
      search_text,
      public.marketplace_overnumbered_search_labels(rarity, card_number, product_variant, item_kind)
    ),
    projected_at = now()
where public.marketplace_append_search_labels(
        search_text,
        public.marketplace_overnumbered_search_labels(rarity, card_number, product_variant, item_kind)
      ) is distinct from search_text;

commit;
