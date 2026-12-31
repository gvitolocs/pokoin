-- The table layout of the marketplace database, without rows, owners or grants.
-- Taken from production (PostgreSQL 19.0) on 2026-12-30 with pg_dump --schema-only. Only objects the code in this
-- repository names are kept. Do not edit by hand: a change starts as a migration in scripts/sql/.

--
-- PostgreSQL database dump
--


-- Dumped from database version 19.0
-- Dumped by pg_dump version 19.0

SET statement_timeout = 0;
SET lock_timeout = 0;
SET idle_in_transaction_session_timeout = 0;
SET transaction_timeout = 0;
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SELECT pg_catalog.set_config('search_path', '', false);
SET check_function_bodies = false;
SET xmloption = content;
SET client_min_messages = warning;
SET row_security = off;

--
-- Name: cm_prices; Type: SCHEMA; Schema: -; Owner: -
--

CREATE SCHEMA cm_prices;


--
-- Name: citext; Type: EXTENSION; Schema: -; Owner: -
--

CREATE EXTENSION IF NOT EXISTS citext WITH SCHEMA public;


--
-- Name: pg_prewarm; Type: EXTENSION; Schema: -; Owner: -
--

CREATE EXTENSION IF NOT EXISTS pg_prewarm WITH SCHEMA public;


--
-- Name: pg_trgm; Type: EXTENSION; Schema: -; Owner: -
--

CREATE EXTENSION IF NOT EXISTS pg_trgm WITH SCHEMA public;


--
-- Name: pgcrypto; Type: EXTENSION; Schema: -; Owner: -
--

CREATE EXTENSION IF NOT EXISTS pgcrypto WITH SCHEMA public;


--
-- Name: unaccent; Type: EXTENSION; Schema: -; Owner: -
--

CREATE EXTENSION IF NOT EXISTS unaccent WITH SCHEMA public;


--
-- Name: ct_product_digits(text); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.ct_product_digits(raw text) RETURNS text
    LANGUAGE sql IMMUTABLE
    AS $$
  select case
           when btrim(raw, E' \t\n\r\f\x0B') ~ '^[0-9]{1,20}$'
                and trim(leading '0' from btrim(raw, E' \t\n\r\f\x0B')) <> ''
             then btrim(raw, E' \t\n\r\f\x0B')
         end;
$$;


--
-- Name: marketplace_append_search_labels(text, text); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_append_search_labels(p_search_text text, p_labels text) RETURNS text
    LANGUAGE sql IMMUTABLE
    AS $$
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


--
-- Name: marketplace_blueprint_artists_copy_same_art(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_blueprint_artists_copy_same_art() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'public'
    AS $$
declare
  v text;
begin
  if new.source = 'same_artwork' or pg_trigger_depth() > 1 then
    return new;
  end if;
  select c.version into v
  from public.marketplace_search_candidates c
  where c.card_id = new.card_id
  limit 1;
  if coalesce(v, '') <> '' then
    perform public.marketplace_copy_same_art_artists(v);
  end if;
  return new;
end;
$$;


--
-- Name: marketplace_candidates_pokedex_sort_after_insert(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_candidates_pokedex_sort_after_insert() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'public'
    AS $$
begin
  if pg_trigger_depth() > 1 then
    return null;
  end if;
  perform public.marketplace_refresh_artwork_cluster_sort(
    array(select distinct version from new_table where coalesce(version, '') <> '')
  );
  return null;
end;
$$;


--
-- Name: marketplace_candidates_pokedex_sort_after_update(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_candidates_pokedex_sort_after_update() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'public'
    AS $$
begin
  if pg_trigger_depth() > 1 then
    return null;
  end if;
  perform public.marketplace_refresh_artwork_cluster_sort(
    array(
      select distinct version
      from (
        select version from new_table
        union
        select version from old_table
      ) s
      where coalesce(version, '') <> ''
    )
  );
  return null;
end;
$$;


--
-- Name: marketplace_candidates_pull_artist(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_candidates_pull_artist() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'public'
    AS $$
declare
  src_artist text;
  src_illustrator text;
begin
  select a.artist, a.illustrator
  into src_artist, src_illustrator
  from public.marketplace_blueprint_artists a
  where a.card_id = new.card_id;
  if found then
    new.artist := src_artist;
    new.illustrator := src_illustrator;
  end if;
  return new;
end;
$$;


--
-- Name: marketplace_candidates_pull_pokedex_sort(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_candidates_pull_pokedex_sort() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'public'
    AS $$
declare
  dex integer;
  era integer;
begin
  select pokedex_num into dex
    from public.pokoin_pokedex_name_sort
   where name = new.name;
  if found then
    new.pokedex_num := dex;
  elsif tg_op = 'INSERT' then
    new.pokedex_num := 10000;
  end if;

  select expansion_sort into era
    from public.pokoin_expansion_name_sort
   where expansion_name = new.expansion_name;
  if found then
    new.expansion_sort := era;
  end if;

  return new;
end;
$$;


--
-- Name: marketplace_candidates_sync_artist(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_candidates_sync_artist() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'public'
    AS $$
begin
  if tg_op = 'DELETE' then
    update public.marketplace_search_candidates
    set artist = '', illustrator = ''
    where card_id = old.card_id;
    return old;
  end if;
  update public.marketplace_search_candidates
  set
    artist = new.artist,
    illustrator = new.illustrator
  where card_id = new.card_id;
  return new;
end;
$$;


--
-- Name: marketplace_cards_resolve_printed_number(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_cards_resolve_printed_number() RETURNS trigger
    LANGUAGE plpgsql
    AS $_$
declare
  recovered text;
  blueprint_image text;
begin
  if new.product_type is distinct from 'card' then
    return new;
  end if;
  if coalesce(new.card_number, '') !~ '^[0-9]{4,}$' then
    return new;
  end if;
  select b.blueprint#>>'{image,url}' into blueprint_image
  from public.pokoin_pokemon_blueprints b
  where b.id = new.ct_id;
  recovered := coalesce(
    nullif(public.marketplace_collector_from_image_url(blueprint_image), ''),
    nullif(public.marketplace_collector_from_image_url(new.cdn_image_url), ''),
    nullif(public.marketplace_collector_from_image_url(new.image_url), ''),
    nullif(public.marketplace_collector_from_image_url(new.preview_image_url), '')
  );
  if recovered <> '' then
    new.card_number := recovered;
  end if;
  return new;
end;
$_$;


--
-- Name: marketplace_cards_resolve_printed_rarity(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_cards_resolve_printed_rarity() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
declare
  ct_rarity text;
begin
  if new.product_type is distinct from 'card' then
    return new;
  end if;
  select b.blueprint#>>'{fixed_properties,pokemon_rarity}'
    into ct_rarity
  from public.pokoin_pokemon_blueprints b
  where b.id = new.ct_id;
  new.card_number := public.marketplace_printed_card_number(new.card_number, ct_rarity);
  return new;
end;
$$;


--
-- Name: marketplace_cards_sanitize_tag_team_name(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_cards_sanitize_tag_team_name() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
begin
  if new.product_type is distinct from 'card' then
    return new;
  end if;
  new.name := public.marketplace_sanitize_card_name(new.name);
  return new;
end;
$$;


--
-- Name: marketplace_cards_set_rarity_kind(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_cards_set_rarity_kind() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
begin
  new.rarity_kind := public.marketplace_rarity_kind(new.rarity, new.card_number);
  return new;
end;
$$;


--
-- Name: marketplace_collector_from_image_url(text); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_collector_from_image_url(value text) RETURNS text
    LANGUAGE plpgsql IMMUTABLE
    AS $_$
declare
  base text;
  matched text[];
begin
  base := regexp_replace(regexp_replace(coalesce(value, ''), '[?#].*$', ''), '^.*/', '');
  matched := regexp_match(base, '(?:^|-)([0-9]{1,4}[A-Za-z]?)-([0-9]{2,4})(?:[-.]|$)');
  if matched is null then
    return '';
  end if;
  return matched[1] || '/' || matched[2];
end;
$_$;


--
-- Name: marketplace_copy_same_art_artists(text); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_copy_same_art_artists(p_version text DEFAULT NULL::text) RETURNS integer
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'public'
    AS $$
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
$$;


--
-- Name: marketplace_is_energy_name(text); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_is_energy_name(p_name text) RETURNS boolean
    LANGUAGE sql IMMUTABLE PARALLEL SAFE
    AS $_$
  select trim(coalesce(p_name, '')) ~* 'energy$'
$_$;


--
-- Name: marketplace_is_overnumbered_number(text); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_is_overnumbered_number(p_card_number text) RETURNS boolean
    LANGUAGE sql IMMUTABLE
    AS $$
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


--
-- Name: marketplace_listing_ct_identity_guard(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_listing_ct_identity_guard() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
begin
  if new.source_listing_id not like 'ct:%'
     or new.status not in ('active', 'paused', 'sold_out') then
    return new;
  end if;
  perform pg_advisory_xact_lock(hashtextextended(new.seller_uid || '|' || new.source_listing_id, 144));
  if exists (
    select 1
    from public.marketplace_user_listings other
    where other.seller_uid = new.seller_uid
      and other.source_listing_id = new.source_listing_id
      and other.id <> new.id
      and other.status in ('active', 'paused', 'sold_out')
      and (other.source = 'cardtrader_seller_import') <> (new.source = 'cardtrader_seller_import')
  ) then
    raise exception using
      errcode = '23505',
      message = 'listing_ct_identity_taken',
      detail = format('seller %s already has a live listing for %s', new.seller_uid, new.source_listing_id),
      constraint = 'marketplace_user_listings_ct_identity';
  end if;
  return new;
end;
$$;


--
-- Name: marketplace_listing_event_log(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_listing_event_log() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
declare
  -- The row the event describes and the values that key it. Every name here is
  -- deliberately unlike a column of any table the statement below touches:
  -- plpgsql replaces a bare word that is both a variable and a column with the
  -- variable, silently.
  ev_row record;
  ev_seller text;
  ev_rev bigint;
  ev_cause text;
  ev_mutation text;
  -- How urgently the delivery of this event is wanted: 0 first, 1 behind it (2.5).
  ev_rank smallint;
  ev_key text;
  ev_prefix text;
  -- The whitespace `ct_product_digits` trims, which for ASCII text is space, tab,
  -- newline, carriage return, form feed and vertical tab. The vertical tab is
  -- written as `\x0B`: an escape string reads `\v` as the letter v, so writing it
  -- that way would trim a v off a value. Both halves of ct_product_id strip
  -- exactly this, so an event never names a product different from the one
  -- `listings` names.
  ev_space text := E' \t\n\r\f\x0B';
  ev_price numeric;
  -- PKN_PER_EUR_CENT (crates/commerce/src/domain/money.rs), display only.
  ev_pkn_per_cent numeric := 2;
begin
  -- The event follows a number that moved, whoever moved it. An insert always
  -- has one; an update only when it changed the row's number, so a statement
  -- that touched nothing a consumer mirrors writes nothing.
  if tg_op = 'INSERT' then
    ev_row := new;
    ev_rev := new.revision;
    ev_cause := 'listing.create';
    ev_mutation := 'LISTING_CREATED';
  elsif tg_op = 'UPDATE' then
    if new.revision is not distinct from old.revision then
      -- Nothing a consumer mirrors moved, so nothing is written — and the row is
      -- left here, before anything reads ev_row. PL/pgSQL evaluates every field
      -- reference of an expression: `x and ev_row.col …` fails on a record it
      -- never assigned even when x is false. A trigger on this table must never
      -- break a write that works today.
      return new;
    end if;
    ev_row := new;
    ev_rev := new.revision;
    if new.status = 'inactive' then
      -- The seller's delete: off the market, and still on the books.
      ev_cause := 'listing.destroy';
      ev_mutation := 'LISTING_DELETED';
    else
      -- Three causes and no per-field one (1.1). `mutation` is the outbox vocabulary
      -- of listing_sync.rs:mutation() read off the row pair, for the logs only and
      -- close to that function, not equal to it — the header of
      -- scripts/sql/179_seller_event_trigger.sql names where the two differ. A write
      -- path that changes the row without an outbox row still gets a word for it.
      ev_cause := 'listing.update';
      ev_mutation := case
          when new.status = 'sold_out' or coalesce(new.quantity_available, 0) <= 0
            then 'LISTING_SOLD'
          when new.status = 'paused' then 'LISTING_DEACTIVATED'
          when new.status = 'active' and coalesce(old.status, '') not in ('', 'active')
            then 'LISTING_REACTIVATED'
          when new.price_pkn is distinct from old.price_pkn then 'LISTING_PRICE_CHANGED'
          when new.quantity_available is distinct from old.quantity_available
            then 'LISTING_QUANTITY_CHANGED'
          else 'LISTING_UPDATED' end;
    end if;
  else
    ev_row := old;
    -- A delete draws a number of its own, so it cannot be swallowed by the key of
    -- the update before it. And it takes the greater of that draw and the row's own
    -- number plus one: a number raised by hand above what the sequence has reached
    -- must not leave the delete below what a reader already holds. No number at all
    -- counts as 0 here.
    ev_rev := greatest(nextval('public.marketplace_listing_revision_seq'),
                       coalesce(old.revision, 0) + 1);
    ev_cause := 'listing.destroy';
    ev_mutation := 'LISTING_DELETED';
  end if;

  -- Every branch assigned ev_row by now: an update that moved no number left at
  -- its own return. A row of no seller or of no number cannot be keyed, and an
  -- event nobody can order is worse than none.
  if coalesce(ev_row.seller_uid, '') = '' or ev_rev is null or ev_row.id is null then
    if tg_op = 'DELETE' then
      return old;
    end if;
    return new;
  end if;

  ev_seller := ev_row.seller_uid;
  -- A `numeric` that is not finite cannot enter jsonb at all: `Infinity` and
  -- `NaN` raise there and the listing write would fail with them. A price that
  -- got past its own check is therefore read as zero here, and only here. The
  -- test is arithmetic because jsonb refuses a value that is not equal to any
  -- number: multiplying by zero leaves a finite price at zero, and turns
  -- `Infinity`, `-Infinity` and `NaN` into `NaN`, which equals no number. Both
  -- sides carry an explicit type so the statement resolves the same way every
  -- version does.
  ev_price := case
      when ev_row.price_pkn::numeric * 0::numeric = 0::numeric
        then ev_row.price_pkn::numeric
      else 0::numeric end;
  ev_key := 'listing:' || ev_row.id::text || ':' || ev_rev::text;
  -- The `ct:` half of ct_product_id; the link table is the other half, below.
  ev_prefix := btrim(case when ev_row.source_listing_id like 'ct:%'
                          then substr(ev_row.source_listing_id, 4)
                          else '' end, ev_space);
  -- 182's one addition. A reprice storm writes `LISTING_PRICE_CHANGED` or
  -- `LISTING_UPDATED` and nothing else, so those two words are the bulk that may
  -- wait; a sale, a delete and a status change stay at 0 and are claimed first.
  -- Every branch above assigned ev_mutation, and the early returns left before it.
  ev_rank := case when ev_mutation in ('LISTING_PRICE_CHANGED', 'LISTING_UPDATED')
                  then 1 else 0 end;

  -- One statement per event, in the shape of LOG_SQL
  -- (crates/commerce/src/seller_api.rs): a seller with no unrevoked grant
  -- costs the exists() probe and nothing else — no event row, so the
  -- returning list is empty and the fan-out writes no delivery either. The
  -- key of the spec's 1.3 makes a change written twice one event.
  with ev as (
    insert into public.seller_api_events (seller_uid, event_id, cause, body)
    select ev_seller, ev_key, ev_cause,
           jsonb_build_object(
             'id', ev_key,
             'time', extract(epoch from now())::bigint,
             'cause', ev_cause,
             'object_class', 'Listing',
             'object_id', ev_row.id::text,
             'mode', 'live',
             'data', jsonb_build_object(
               'listing_id', ev_row.id::text,
               'revision', ev_rev,
               'transaction', pg_current_xact_id()::text,
               'occurred_at', to_char(now() at time zone 'utc', 'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"'),
               'card_id', coalesce(ev_row.card_id, ''),
               'game', case when coalesce(ev_row.marketplace_game, '') = ''
                            then 'pokemon' else ev_row.marketplace_game end,
               'name', coalesce(ev_row.card_name, ''),
               'set_name', coalesce(ev_row.set_name, ''),
               'collector_number', coalesce(ev_row.collector_number, ''),
               'quantity', coalesce(ev_row.quantity_available, 0),
               'status', coalesce(ev_row.status, ''),
               'price_pkn', ev_price,
               'price_eur_cents', round(ev_price / ev_pkn_per_cent),
               'condition', coalesce(ev_row.condition, ''),
               'language', coalesce(ev_row.language, ''),
               'reverse', coalesce(ev_row.reverse, false),
               'first_edition', coalesce(ev_row.first_edition, false),
               'signed', coalesce(ev_row.signed, false),
               'altered', coalesce(ev_row.altered, false),
               'foil_state', coalesce(ev_row.foil_state, ''),
               'variant_state', coalesce(ev_row.variant_state, ''),
               'sealed', coalesce(ev_row.sealed, false),
               'graded', coalesce(ev_row.graded, false),
               'location', coalesce(ev_row.location, ''),
               -- Only digits name a product, and never all of them: the same
               -- test the read of a listing applies (ct_product_digits).
               'ct_product_id', case
                   when ev_prefix ~ '^[0-9]{1,20}$'
                        and trim(leading '0' from ev_prefix) <> '' then ev_prefix
                   else (select btrim(l.ct_product_id, ev_space)
                           from public.marketplace_cardtrader_product_links l
                          where l.listing_id = ev_row.id
                            and btrim(l.ct_product_id, ev_space) ~ '^[0-9]{1,20}$'
                            and trim(leading '0' from btrim(l.ct_product_id, ev_space)) <> ''
                          limit 1)
                 end,
               'source_listing_id', coalesce(ev_row.source_listing_id, ''),
               'deleted', (tg_op = 'DELETE'),
               'mutation', ev_mutation,
               'cause_detail', ''
             ))::text
    where exists (select 1 from public.seller_api_grants g
                   where g.seller_uid = ev_seller and g.revoked_at is null)
    on conflict (seller_uid, event_id) do nothing
    returning id
  )
  insert into public.seller_webhook_deliveries (grant_id, event_pk, rank)
  select g.id, ev.id, ev_rank
    from ev, public.seller_api_grants g
   where g.seller_uid = ev_seller
     and g.revoked_at is null
     and g.webhook_url <> ''
  on conflict (grant_id, event_pk) do nothing;

  if tg_op = 'DELETE' then
    return old;
  end if;
  return new;
end;
$$;


--
-- Name: marketplace_listing_link_bump(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_listing_link_bump() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
declare
  -- The listings this statement moved onto or off a product. Every name here, and every
  -- alias below, is unlike a column of either table: plpgsql replaces a bare word that is
  -- both a variable and a column with the variable, silently.
  raised uuid[];
begin
  -- Which listings carry a different product than before this statement. Each event reads
  -- only the transition tables its own trigger declared (see the header).
  if tg_op = 'INSERT' then
    -- The new row's product is the whole change: 089's key lets one link row name a
    -- listing, so nothing named it before.
    select array_agg(distinct link_new.listing_id)
      into raised
      from new_rows link_new
     where link_new.listing_id is not null
       and public.ct_product_digits(link_new.ct_product_id) is not null;
  elsif tg_op = 'DELETE' then
    select array_agg(distinct link_old.listing_id)
      into raised
      from old_rows link_old
     where link_old.listing_id is not null
       and public.ct_product_digits(link_old.ct_product_id) is not null;
  else
    -- One row per listing either side named, with the product it stood on before and the
    -- one it stands on after. An aggregate, not a `limit 1` read: two rows naming one
    -- listing is odd data, not an error, and must not be read either way by chance.
    select array_agg(moved.id order by moved.id)
      into raised
      from (
        select named.listing_id as id,
               max(named.product) filter (where named.side = 'before') as was_product,
               max(named.product) filter (where named.side = 'after') as now_product
          from (
                select link_old.listing_id,
                       public.ct_product_digits(link_old.ct_product_id) as product,
                       'before' as side
                  from old_rows link_old
                union all
                select link_new.listing_id,
                       public.ct_product_digits(link_new.ct_product_id),
                       'after'
                  from new_rows link_new
               ) named
         where named.listing_id is not null
         group by named.listing_id
      ) moved
     where moved.was_product is distinct from moved.now_product;
  end if;

  if raised is null then return null; end if;

  -- Of those, only the listings whose own `ct:` prefix names no product: for a listing
  -- whose prefix names one, 179's body reads the prefix and never looks at the link row,
  -- so its event names the same product whatever this statement did. A listing no longer
  -- in the table drops out here, no event and no error, and this sort is the lock order.
  -- This read is a filter, nothing more — the value a concurrent session is committing is
  -- not visible here — so the same test is applied to the locked rows below.
  select array_agg(l.id order by l.id)
    into raised
    from public.marketplace_user_listings l
   where l.id = any (raised)
     and public.ct_product_digits(case when l.source_listing_id like 'ct:%'
                                       then substr(l.source_listing_id, 4)
                                       else '' end) is null;

  if raised is null then return null; end if;

  -- All of them, in ascending id, before any is written: one order for two statements.
  perform 1
    from public.marketplace_user_listings l
   where l.id = any (raised)
   order by l.id for no key update;

  -- One statement for a statement's worth of link rows. 180's floor is what the number is
  -- measured against, and no number at all counts as 0. The prefix is read a second time
  -- here, on rows this statement holds: a session that committed one while this trigger
  -- waited above has changed what that listing's event names, and a listing whose event
  -- names the same product as before is raised by nothing.
  update public.marketplace_user_listings l
     set revision = greatest(nextval('public.marketplace_listing_revision_seq'),
                             coalesce(l.revision, 0) + 1)
   where l.id = any (raised)
     and public.ct_product_digits(case when l.source_listing_id like 'ct:%'
                                       then substr(l.source_listing_id, 4)
                                       else '' end) is null;

  return null;
end;
$$;


--
-- Name: marketplace_listing_revision_bump(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_listing_revision_bump() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
begin
  if tg_op = 'INSERT' then
    new.revision := nextval('public.marketplace_listing_revision_seq');
    return new;
  end if;

  -- The statement moved the number itself: that is the value it wanted, as
  -- long as it does not unwind what the row already carries.
  if new.revision is distinct from old.revision then
    if new.revision < old.revision then
      raise exception using
        errcode = '22023',
        message = 'listing_revision_lowered',
        detail = format('revision %s is below the stored %s', new.revision, old.revision);
    end if;
    return new;
  end if;

  if new.quantity_available is distinct from old.quantity_available
     or new.status is distinct from old.status
     or new.price_pkn is distinct from old.price_pkn
     or new.location is distinct from old.location
     or new.card_id is distinct from old.card_id
     or new.marketplace_game is distinct from old.marketplace_game
     or new.condition is distinct from old.condition
     or new.language is distinct from old.language
     or new.reverse is distinct from old.reverse
     or new.first_edition is distinct from old.first_edition
     or new.signed is distinct from old.signed
     or new.altered is distinct from old.altered
     or new.foil_state is distinct from old.foil_state
     or new.variant_state is distinct from old.variant_state
     or new.sealed is distinct from old.sealed
     or new.graded is distinct from old.graded
     or new.source_listing_id is distinct from old.source_listing_id then
    new.revision := greatest(nextval('public.marketplace_listing_revision_seq'), old.revision + 1);
  end if;
  return new;
end;
$$;


--
-- Name: marketplace_overnumbered_search_labels(text, text, text, text); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_overnumbered_search_labels(p_rarity text, p_card_number text, p_product_variant text, p_item_kind text) RETURNS text
    LANGUAGE sql STABLE
    AS $_$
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
$_$;


--
-- Name: marketplace_pack_pokedex_sort(integer, integer); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_pack_pokedex_sort(pokedex_num integer, cluster_oldest integer) RETURNS bigint
    LANGUAGE sql IMMUTABLE
    AS $$
  select (greatest(coalesce(pokedex_num, 10000), 0)::bigint * 1000000)
       + greatest(coalesce(cluster_oldest, 0), 0)::bigint;
$$;


--
-- Name: marketplace_printed_card_number(text, text); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_printed_card_number(card_number text, pokemon_rarity text) RETURNS text
    LANGUAGE plpgsql IMMUTABLE
    AS $_$
declare
  number text := trim(both from coalesce(card_number, ''));
  rarity text := trim(both from coalesce(pokemon_rarity, ''));
begin
  if number like '%|%' then
    return number;
  end if;
  if number !~ '^[0-9]{1,4}[A-Za-z]?/[0-9]{2,4}$' then
    return number;
  end if;
  if rarity = '' or rarity ~* '^(card|cards|common|uncommon|fixed|promo|no rarity|oversized|unknown|pokemon|pokémon|product|singles?)$' then
    return number;
  end if;
  return rarity || ' | ' || number;
end;
$_$;


--
-- Name: marketplace_rarity_kind(text, text); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_rarity_kind(rarity text, card_number text) RETURNS text
    LANGUAGE sql IMMUTABLE
    AS $$
  select case
    when blob ~ 'rainbow|hyper[[:space:]]+rare' then 'rainbow'
    when blob ~ '\mgold\M' then 'gold'
    when blob ~ 'ghost[[:space:]]+rare' then 'ghost'
    else ''
  end
  from (
    select lower(trim(both from concat_ws(' ', coalesce(rarity, ''), coalesce(card_number, '')))) as blob
  ) s
$$;


--
-- Name: marketplace_refresh_artwork_cluster_sort(text[]); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_refresh_artwork_cluster_sort(p_versions text[] DEFAULT NULL::text[]) RETURNS integer
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'public'
    AS $$
declare
  updated_count integer := 0;
begin
  update public.marketplace_search_candidates c
  set
    artwork_cluster_sort = s.cluster_oldest,
    pokedex_sort = public.marketplace_pack_pokedex_sort(c.pokedex_num, s.cluster_oldest)
  from (
    select
      version,
      min(expansion_sort)::integer as cluster_oldest
    from public.marketplace_search_candidates
    where version is not null
      and version <> ''
      and (p_versions is null or version = any(p_versions))
    group by version
  ) s
  where c.version = s.version
    and (
      c.artwork_cluster_sort is distinct from s.cluster_oldest
      or c.pokedex_sort is distinct from public.marketplace_pack_pokedex_sort(c.pokedex_num, s.cluster_oldest)
    );
  get diagnostics updated_count = row_count;
  return updated_count;
end;
$$;


--
-- Name: marketplace_sanitize_card_name(text); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_sanitize_card_name(name text) RETURNS text
    LANGUAGE plpgsql IMMUTABLE
    AS $_$
declare
  cleaned text := trim(both from coalesce(name, ''));
begin
  cleaned := regexp_replace(cleaned, '\s*Tag Team GX\s*$', ' GX', 'i');
  cleaned := regexp_replace(cleaned, '\s+', ' ', 'g');
  return trim(both from cleaned);
end;
$_$;


--
-- Name: marketplace_search_candidates_apply_search_labels(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_search_candidates_apply_search_labels() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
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


--
-- Name: marketplace_search_candidates_copy_same_art_artist(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_search_candidates_copy_same_art_artist() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'public'
    AS $$
begin
  if tg_op = 'DELETE' then
    if coalesce(old.version, '') <> '' then
      perform public.marketplace_copy_same_art_artists(old.version);
    end if;
    return old;
  end if;
  if tg_op = 'UPDATE' and old.version is not distinct from new.version then
    return new;
  end if;
  if coalesce(new.version, '') <> '' then
    perform public.marketplace_copy_same_art_artists(new.version);
  end if;
  if tg_op = 'UPDATE'
    and coalesce(old.version, '') <> ''
    and old.version is distinct from new.version
  then
    perform public.marketplace_copy_same_art_artists(old.version);
  end if;
  return new;
end;
$$;


--
-- Name: marketplace_search_normalize(text); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_search_normalize(value text) RETURNS text
    LANGUAGE sql IMMUTABLE
    AS $$
  select trim(regexp_replace(lower(coalesce(value, '')), '[^a-z0-9]+', ' ', 'g'));
$$;


--
-- Name: marketplace_user_listings_audit(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.marketplace_user_listings_audit() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
declare
  ev text;
  card text;
  q_before integer;
  q_after integer;
  sold_qty integer := 0;
  is_new boolean := false;
  is_sold boolean := false;
  is_removed boolean := false;
  is_cardtrader_link boolean := false;
begin
  if tg_op = 'INSERT' then
    is_cardtrader_link := lower(coalesce(new.source_listing_id, '')) like 'ct:%';
    card := new.card_id;
    ev := 'listed';
    q_before := 0;
    q_after := coalesce(new.quantity_available, 0);
    is_new := true;
  elsif tg_op = 'DELETE' then
    is_cardtrader_link := lower(coalesce(old.source_listing_id, '')) like 'ct:%';
    card := old.card_id;
    q_before := coalesce(old.quantity_available, 0);
    q_after := 0;
    if lower(coalesce(old.status, '')) in ('sold_out', 'sold') or q_before > 0 then
      ev := 'sold';
      sold_qty := q_before;
      is_sold := true;
    else
      ev := 'removed';
      is_removed := true;
    end if;
  else
    is_cardtrader_link := lower(coalesce(new.source_listing_id, old.source_listing_id, '')) like 'ct:%';
    card := coalesce(new.card_id, old.card_id);
    q_before := coalesce(old.quantity_available, 0);
    q_after := coalesce(new.quantity_available, 0);
    if q_after < q_before then
      sold_qty := q_before - q_after;
      is_sold := true;
      ev := case
        when q_after = 0 or lower(coalesce(new.status, '')) in ('sold_out', 'sold')
        then 'sold'
        else 'quantity_decreased'
      end;
    elsif lower(coalesce(new.status, '')) in ('sold_out', 'sold')
      and lower(coalesce(old.status, '')) not in ('sold_out', 'sold') then
      ev := 'sold';
      sold_qty := greatest(q_before, 1);
      is_sold := true;
    elsif lower(coalesce(new.status, '')) in ('paused', 'cancelled', 'removed', 'inactive')
      and lower(coalesce(old.status, '')) = 'active' then
      ev := 'removed';
      is_removed := true;
    else
      ev := 'updated';
    end if;
  end if;

  if is_cardtrader_link and is_sold then
    ev := 'cardtrader_synced';
    sold_qty := 0;
    is_sold := false;
  end if;
  if is_sold and coalesce(current_setting('pokoin.listing_change_source', true), '') like 'channel:%' then
    ev := 'channel_synced';
    sold_qty := 0;
    is_sold := false;
  end if;

  if card is null or card = '' then
    return coalesce(new, old);
  end if;

  insert into public.marketplace_user_listing_events (
    listing_id,
    card_id,
    seller_uid,
    event_type,
    quantity_before,
    quantity_after,
    status_before,
    status_after,
    price_pkn,
    occurred_at
  )
  values (
    coalesce(new.id, old.id),
    card,
    coalesce(new.seller_uid, old.seller_uid, ''),
    ev,
    q_before,
    q_after,
    case when tg_op = 'INSERT' then null else old.status end,
    case when tg_op = 'DELETE' then old.status else new.status end,
    coalesce(new.price_pkn, old.price_pkn),
    now()
  );

  insert into public.marketplace_listing_stats_daily (
    card_id,
    observed_day,
    source,
    new_listings,
    new_quantity,
    sold_listings,
    sold_quantity,
    refreshed_at
  )
  values (
    card,
    (timezone('utc', now()))::date,
    'native',
    case when is_new then 1 else 0 end,
    case when is_new then q_after else 0 end,
    case when is_sold then 1 else 0 end,
    case when is_sold then sold_qty else 0 end,
    now()
  )
  on conflict (card_id, observed_day, source) do update set
    new_listings = public.marketplace_listing_stats_daily.new_listings + excluded.new_listings,
    new_quantity = public.marketplace_listing_stats_daily.new_quantity + excluded.new_quantity,
    sold_listings = public.marketplace_listing_stats_daily.sold_listings + excluded.sold_listings,
    sold_quantity = public.marketplace_listing_stats_daily.sold_quantity + excluded.sold_quantity,
    refreshed_at = now();

  if is_removed then
    null;
  end if;

  return coalesce(new, old);
end;
$$;


--
-- Name: scan_items_guard_event(); Type: FUNCTION; Schema: public; Owner: -
--

CREATE FUNCTION public.scan_items_guard_event() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
begin
  if new.scan_event_id is distinct from old.scan_event_id
    or new.session_id is distinct from old.session_id and new.session_id is not null
    or new.client_sequence is distinct from old.client_sequence
    or new.captured_at is distinct from old.captured_at
    or new.received_at is distinct from old.received_at
    or new.recognition_state is distinct from old.recognition_state
    or new.recognition is distinct from old.recognition
    or new.defaults_version is distinct from old.defaults_version
    or new.defaults_snapshot is distinct from old.defaults_snapshot
    or new.image is distinct from old.image
    or new.batch_id is distinct from old.batch_id
    or new.seller_uid is distinct from old.seller_uid then
    raise exception 'scan event columns are immutable';
  end if;
  return new;
end;
$$;


--
-- Name: breaker; Type: TABLE; Schema: cm_prices; Owner: -
--

CREATE TABLE cm_prices.breaker (
    id smallint NOT NULL,
    open boolean DEFAULT false NOT NULL,
    until timestamp with time zone DEFAULT now() NOT NULL,
    probe_pending boolean DEFAULT false NOT NULL,
    reason text DEFAULT ''::text NOT NULL,
    set_by text DEFAULT ''::text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT breaker_id_check CHECK ((id = 1))
);


--
-- Name: current; Type: TABLE; Schema: cm_prices; Owner: -
--

CREATE TABLE cm_prices.current (
    singleton boolean DEFAULT true NOT NULL,
    snapshot_id bigint NOT NULL,
    switched_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT current_singleton_check CHECK (singleton)
);


--
-- Name: snapshots; Type: TABLE; Schema: cm_prices; Owner: -
--

CREATE TABLE cm_prices.snapshots (
    id bigint NOT NULL,
    published_at timestamp with time zone DEFAULT now() NOT NULL,
    facets integer NOT NULL,
    products integer NOT NULL,
    oldest_observed_at timestamp with time zone,
    newest_observed_at timestamp with time zone,
    note text
);


--
-- Name: snapshots_id_seq; Type: SEQUENCE; Schema: cm_prices; Owner: -
--

CREATE SEQUENCE cm_prices.snapshots_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: snapshots_id_seq; Type: SEQUENCE OWNED BY; Schema: cm_prices; Owner: -
--

ALTER SEQUENCE cm_prices.snapshots_id_seq OWNED BY cm_prices.snapshots.id;


--
-- Name: assistant_user_current_pages; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.assistant_user_current_pages (
    session_id text NOT NULL,
    user_uid text DEFAULT ''::text NOT NULL,
    path text NOT NULL,
    source text DEFAULT 'assistant'::text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT assistant_user_current_pages_path_internal CHECK (((path ~~ '/%'::text) AND (path !~~ '//%'::text) AND (POSITION(('
'::text) IN (path)) = 0) AND (POSITION(('
'::text) IN (path)) = 0))),
    CONSTRAINT assistant_user_current_pages_session_nonempty CHECK ((session_id <> ''::text))
);


--
-- Name: card_name_languages; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.card_name_languages (
    name text NOT NULL,
    language text NOT NULL,
    localized_name text NOT NULL,
    source text DEFAULT ''::text NOT NULL,
    source_id text DEFAULT ''::text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT card_name_languages_language_check CHECK ((language = ANY (ARRAY['en'::text, 'it'::text, 'fr'::text, 'de'::text, 'es'::text, 'jp'::text, 'pt'::text, 'nl'::text, 'pl'::text, 'ru'::text, 'ko'::text, 'zh'::text, 'zht'::text, 'id'::text, 'th'::text, 'vi'::text]))),
    CONSTRAINT card_name_languages_localized_check CHECK ((localized_name <> ''::text)),
    CONSTRAINT card_name_languages_name_check CHECK ((name <> ''::text))
);


--
-- Name: cardmarket_offer_daily; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.cardmarket_offer_daily (
    cm_product_id bigint NOT NULL,
    day date NOT NULL,
    language text NOT NULL,
    condition text NOT NULL,
    seller_type text NOT NULL,
    finish text NOT NULL,
    first_edition text NOT NULL,
    min_cents integer NOT NULL,
    offer_count integer,
    counts_complete boolean,
    asked boolean NOT NULL,
    observed_at timestamp with time zone NOT NULL,
    loaded_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT cardmarket_offer_daily_condition_known CHECK ((condition = ANY (ARRAY['NM'::text, 'SP'::text, 'MP'::text, 'PL'::text, 'Poor'::text, '*'::text]))),
    CONSTRAINT cardmarket_offer_daily_finish_known CHECK ((finish = ANY (ARRAY['Y'::text, 'N'::text, '*'::text]))),
    CONSTRAINT cardmarket_offer_daily_first_edition_known CHECK ((first_edition = ANY (ARRAY['Y'::text, 'N'::text, '*'::text]))),
    CONSTRAINT cardmarket_offer_daily_language_shape CHECK (((language = '*'::text) OR (language ~ '^[A-Z]{2,3}$'::text))),
    CONSTRAINT cardmarket_offer_daily_min_cents_positive CHECK ((min_cents > 0)),
    CONSTRAINT cardmarket_offer_daily_seller_type_known CHECK ((seller_type = ANY (ARRAY['pro'::text, 'private'::text])))
);


--
-- Name: cardmarket_offer_minimums; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.cardmarket_offer_minimums (
    cm_product_id bigint NOT NULL,
    language text NOT NULL,
    condition text NOT NULL,
    finish text NOT NULL,
    first_edition text NOT NULL,
    seller_type text NOT NULL,
    min_cents integer NOT NULL,
    offers integer,
    counts_complete boolean,
    observed_at timestamp with time zone NOT NULL,
    loaded_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: cardmarket_price_guide; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.cardmarket_price_guide (
    game text NOT NULL,
    id_product bigint NOT NULL,
    day date NOT NULL,
    id_category integer,
    avg numeric,
    low numeric,
    trend numeric,
    avg1 numeric,
    avg7 numeric,
    avg30 numeric,
    avg_foil numeric,
    low_foil numeric,
    trend_foil numeric,
    avg1_foil numeric,
    avg7_foil numeric,
    avg30_foil numeric,
    loaded_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: cardmarket_price_guide_runs; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.cardmarket_price_guide_runs (
    game text NOT NULL,
    day date NOT NULL,
    id_game integer NOT NULL,
    products integer NOT NULL,
    changed integer NOT NULL,
    loaded_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: cardrails_auth_codes; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.cardrails_auth_codes (
    code_hash text NOT NULL,
    firebase_uid text NOT NULL,
    email text NOT NULL,
    email_verified boolean DEFAULT false NOT NULL,
    code_challenge text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    expires_at timestamp with time zone NOT NULL
);


--
-- Name: cardtrader_blueprint_daily_analytics; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.cardtrader_blueprint_daily_analytics (
    observed_day date NOT NULL,
    blueprint_id bigint NOT NULL,
    listing_count integer DEFAULT 0 NOT NULL,
    listed_quantity integer DEFAULT 0 NOT NULL,
    seller_count integer DEFAULT 0 NOT NULL,
    sold_count integer DEFAULT 0 NOT NULL,
    sold_quantity integer DEFAULT 0 NOT NULL,
    min_price_pkn numeric,
    median_price_pkn numeric,
    average_price_pkn numeric,
    max_price_pkn numeric,
    previous_min_price_pkn numeric,
    price_change_pct numeric,
    sell_through_rate numeric DEFAULT 0 NOT NULL,
    source_counts jsonb DEFAULT '{}'::jsonb NOT NULL,
    refreshed_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: cardtrader_blueprint_listing_cache; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.cardtrader_blueprint_listing_cache (
    provider text DEFAULT 'cardtrader'::text NOT NULL,
    blueprint_id bigint NOT NULL,
    pokoin_card_id text DEFAULT ''::text NOT NULL,
    cheapest_price_eur numeric,
    cheapest_price_pkn numeric,
    eligible_listing_count integer DEFAULT 0 CONSTRAINT cardtrader_blueprint_listing_ca_eligible_listing_count_not_null NOT NULL,
    eligible_quantity integer DEFAULT 0 NOT NULL,
    sample_listing_id text DEFAULT ''::text NOT NULL,
    sample_product_id text DEFAULT ''::text NOT NULL,
    shipping_mode text DEFAULT ''::text NOT NULL,
    seller_country_code text DEFAULT ''::text NOT NULL,
    source_snapshot_at timestamp with time zone,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT cardtrader_blueprint_listing_cache_eligible_listing_count_check CHECK ((eligible_listing_count >= 0)),
    CONSTRAINT cardtrader_blueprint_listing_cache_eligible_quantity_check CHECK ((eligible_quantity >= 0))
);


--
-- Name: cardtrader_blueprint_population_daily; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.cardtrader_blueprint_population_daily (
    observed_day date NOT NULL,
    blueprint_id bigint NOT NULL,
    listing_count integer DEFAULT 0 NOT NULL,
    listed_quantity integer DEFAULT 0 NOT NULL,
    seller_count integer DEFAULT 0 NOT NULL,
    new_listings integer DEFAULT 0 NOT NULL,
    new_quantity integer DEFAULT 0 NOT NULL,
    capped boolean DEFAULT false NOT NULL,
    refreshed_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: cardtrader_facet_price_runs; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.cardtrader_facet_price_runs (
    game text NOT NULL,
    refreshed_at timestamp with time zone NOT NULL,
    source_at timestamp with time zone,
    row_count integer DEFAULT 0 NOT NULL,
    written integer DEFAULT 0 NOT NULL,
    deleted integer DEFAULT 0 NOT NULL
);


--
-- Name: cardtrader_facet_prices; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.cardtrader_facet_prices (
    game text NOT NULL,
    card_id bigint NOT NULL,
    language text NOT NULL,
    condition text NOT NULL,
    foil boolean NOT NULL,
    first_edition boolean NOT NULL,
    min_pkn numeric NOT NULL,
    offers integer DEFAULT 0 NOT NULL,
    basis text NOT NULL,
    refreshed_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT cardtrader_facet_prices_basis_check CHECK ((basis = ANY (ARRAY['pro'::text, 'zero'::text]))),
    CONSTRAINT cardtrader_facet_prices_min_pkn_check CHECK ((min_pkn > (0)::numeric))
);


--
-- Name: cardtrader_market_listing_removed_history; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.cardtrader_market_listing_removed_history (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    provider text DEFAULT 'cardtrader'::text NOT NULL,
    external_listing_id text CONSTRAINT cardtrader_market_listing_removed__external_listing_id_not_null NOT NULL,
    external_product_id text DEFAULT ''::text CONSTRAINT cardtrader_market_listing_removed__external_product_id_not_null NOT NULL,
    blueprint_id bigint,
    cardtrader_blueprint_id bigint,
    pokoin_card_id text DEFAULT ''::text CONSTRAINT cardtrader_market_listing_removed_histo_pokoin_card_id_not_null NOT NULL,
    seller_account_id text DEFAULT ''::text CONSTRAINT cardtrader_market_listing_removed_hi_seller_account_id_not_null NOT NULL,
    seller_account_name text DEFAULT ''::text CONSTRAINT cardtrader_market_listing_removed__seller_account_name_not_null NOT NULL,
    seller_country text DEFAULT ''::text CONSTRAINT cardtrader_market_listing_removed_histo_seller_country_not_null NOT NULL,
    seller_type text DEFAULT ''::text NOT NULL,
    quantity integer DEFAULT 0 NOT NULL,
    condition text DEFAULT ''::text NOT NULL,
    language text DEFAULT ''::text NOT NULL,
    price numeric,
    price_cents integer,
    currency text DEFAULT ''::text NOT NULL,
    properties jsonb DEFAULT '{}'::jsonb NOT NULL,
    raw_metadata jsonb DEFAULT '{}'::jsonb NOT NULL,
    first_seen_at timestamp with time zone,
    last_seen_at timestamp with time zone,
    imported_at timestamp with time zone,
    last_snapshot_updated_at timestamp with time zone,
    removed_day date NOT NULL,
    archived_at timestamp with time zone DEFAULT now() NOT NULL,
    archive_reason text DEFAULT 'missing_from_cardtrader_market_snapshot'::text CONSTRAINT cardtrader_market_listing_removed_histo_archive_reason_not_null NOT NULL,
    archive_metadata jsonb DEFAULT '{}'::jsonb CONSTRAINT cardtrader_market_listing_removed_his_archive_metadata_not_null NOT NULL,
    status text DEFAULT 'confirmed'::text NOT NULL,
    resolved_at timestamp with time zone,
    CONSTRAINT cardtrader_market_listing_removed_history_quantity_check CHECK ((quantity >= 0))
);


--
-- Name: cardtrader_market_listing_snapshots; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.cardtrader_market_listing_snapshots (
    provider text DEFAULT 'cardtrader'::text NOT NULL,
    external_listing_id text CONSTRAINT cardtrader_market_listing_snapshot_external_listing_id_not_null NOT NULL,
    external_product_id text DEFAULT ''::text CONSTRAINT cardtrader_market_listing_snapshot_external_product_id_not_null NOT NULL,
    blueprint_id bigint,
    cardtrader_blueprint_id bigint,
    pokoin_card_id text DEFAULT ''::text NOT NULL,
    seller_account_id text DEFAULT ''::text NOT NULL,
    seller_account_name text DEFAULT ''::text CONSTRAINT cardtrader_market_listing_snapshot_seller_account_name_not_null NOT NULL,
    seller_country text DEFAULT ''::text NOT NULL,
    seller_type text DEFAULT ''::text NOT NULL,
    quantity integer DEFAULT 0 NOT NULL,
    condition text DEFAULT ''::text NOT NULL,
    language text DEFAULT ''::text NOT NULL,
    price numeric,
    price_cents integer,
    currency text DEFAULT ''::text NOT NULL,
    properties jsonb DEFAULT '{}'::jsonb NOT NULL,
    raw_metadata jsonb DEFAULT '{}'::jsonb NOT NULL,
    first_seen_at timestamp with time zone DEFAULT now() NOT NULL,
    last_seen_at timestamp with time zone DEFAULT now() NOT NULL,
    imported_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT cardtrader_market_listing_snapshots_quantity_check CHECK ((quantity >= 0))
)
WITH (autovacuum_vacuum_scale_factor='0.05', autovacuum_analyze_scale_factor='0.02');


--
-- Name: pokoin_pokemon_blueprints; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.pokoin_pokemon_blueprints (
    id bigint NOT NULL,
    name text NOT NULL,
    version text,
    game_id integer NOT NULL,
    category_id integer,
    expansion_id integer,
    image_url text,
    cardtrader_image_url text,
    cdn_image_url text,
    cdn_object_key text,
    preview_image_url text,
    preview_object_key text,
    homepage_image_url text,
    homepage_object_key text,
    card_palette jsonb DEFAULT '{}'::jsonb NOT NULL,
    emoji text DEFAULT ''::text NOT NULL,
    card_market_ids jsonb,
    tcg_player_ids jsonb,
    editable_properties jsonb DEFAULT '[]'::jsonb NOT NULL,
    blueprint jsonb NOT NULL,
    expansion jsonb,
    imported_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: cardtrader_pokemon_blueprints; Type: VIEW; Schema: public; Owner: -
--

CREATE VIEW public.cardtrader_pokemon_blueprints AS
 SELECT id,
    name,
    version,
    game_id,
    category_id,
    expansion_id,
    image_url,
    cardtrader_image_url,
    cdn_image_url,
    cdn_object_key,
    preview_image_url,
    preview_object_key,
    homepage_image_url,
    homepage_object_key,
    card_palette,
    emoji,
    card_market_ids,
    tcg_player_ids,
    editable_properties,
    blueprint,
    expansion,
    imported_at
   FROM public.pokoin_pokemon_blueprints;


--
-- Name: pokoin_pokemon_expansions; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.pokoin_pokemon_expansions (
    expansion_id integer,
    game_id integer DEFAULT 5 NOT NULL,
    code text,
    name text NOT NULL,
    normalized_name text NOT NULL,
    compact_name text,
    name_tokens text[] DEFAULT '{}'::text[] NOT NULL,
    source_asset_code text,
    symbol_image_url text,
    symbol_object_key text,
    symbol_imported_at timestamp with time zone,
    logo_image_url text,
    logo_object_key text,
    logo_imported_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    nationality text DEFAULT 'unknown'::text NOT NULL,
    milo_gallery text DEFAULT 'none'::text NOT NULL,
    official_id text DEFAULT ''::text NOT NULL,
    official_name text DEFAULT ''::text NOT NULL,
    official_source text DEFAULT ''::text NOT NULL,
    kind text DEFAULT 'unmatched'::text NOT NULL,
    listed boolean DEFAULT false NOT NULL,
    catalog_card_count integer DEFAULT 0 NOT NULL,
    CONSTRAINT pokoin_pokemon_expansions_kind_check CHECK ((kind = ANY (ARRAY['official'::text, 'promo'::text, 'subset'::text, 'side_product'::text, 'sealed'::text, 'unmatched'::text]))),
    CONSTRAINT pokoin_pokemon_expansions_milo_gallery_check CHECK ((milo_gallery = ANY (ARRAY['western'::text, 'japanese'::text, 'chinese'::text, 'none'::text]))),
    CONSTRAINT pokoin_pokemon_expansions_nationality_check CHECK ((nationality = ANY (ARRAY['western'::text, 'japanese'::text, 'chinese'::text, 'korean'::text, 'product'::text, 'unknown'::text, 'indonesian'::text, 'thai'::text, 'idth'::text, 'french'::text, 'german'::text, 'american'::text])))
);


--
-- Name: cardtrader_pokemon_expansions; Type: VIEW; Schema: public; Owner: -
--

CREATE VIEW public.cardtrader_pokemon_expansions AS
 SELECT expansion_id,
    game_id,
    code,
    name,
    normalized_name,
    compact_name,
    name_tokens,
    source_asset_code,
    symbol_image_url,
    symbol_object_key,
    symbol_imported_at,
    logo_image_url,
    logo_object_key,
    logo_imported_at,
    created_at,
    updated_at,
    nationality,
    milo_gallery,
    official_id,
    official_name,
    official_source,
    kind,
    listed
   FROM public.pokoin_pokemon_expansions;


--
-- Name: cardtrader_seller_stock_daily; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.cardtrader_seller_stock_daily (
    snapshot_date date NOT NULL,
    seller_id bigint NOT NULL,
    username text NOT NULL,
    country_code text DEFAULT ''::text NOT NULL,
    user_type text DEFAULT ''::text NOT NULL,
    can_sell_via_hub boolean DEFAULT false NOT NULL,
    can_sell_sealed_with_ct_zero boolean DEFAULT false CONSTRAINT cardtrader_seller_stock_dai_can_sell_sealed_with_ct_ze_not_null NOT NULL,
    game_id smallint NOT NULL,
    listing_count integer NOT NULL,
    total_quantity bigint NOT NULL,
    unique_blueprints integer NOT NULL,
    asking_total_cents bigint NOT NULL,
    market_floor_cents bigint NOT NULL,
    sole_seller_listings integer DEFAULT 0 NOT NULL,
    sole_seller_asking_cents bigint DEFAULT 0 NOT NULL,
    top_items jsonb DEFAULT '[]'::jsonb NOT NULL,
    refreshed_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT cardtrader_seller_stock_daily_asking_total_cents_check CHECK ((asking_total_cents >= 0)),
    CONSTRAINT cardtrader_seller_stock_daily_listing_count_check CHECK ((listing_count >= 0)),
    CONSTRAINT cardtrader_seller_stock_daily_market_floor_cents_check CHECK ((market_floor_cents >= 0)),
    CONSTRAINT cardtrader_seller_stock_daily_sole_seller_asking_cents_check CHECK ((sole_seller_asking_cents >= 0)),
    CONSTRAINT cardtrader_seller_stock_daily_sole_seller_listings_check CHECK ((sole_seller_listings >= 0)),
    CONSTRAINT cardtrader_seller_stock_daily_total_quantity_check CHECK ((total_quantity >= 0)),
    CONSTRAINT cardtrader_seller_stock_daily_unique_blueprints_check CHECK ((unique_blueprints >= 0))
)
PARTITION BY RANGE (snapshot_date);


--
-- Name: cardtrader_seller_stock_latest; Type: VIEW; Schema: public; Owner: -
--

CREATE VIEW public.cardtrader_seller_stock_latest AS
 WITH latest AS (
         SELECT max(cardtrader_seller_stock_daily.snapshot_date) AS d
           FROM public.cardtrader_seller_stock_daily
        )
 SELECT s.snapshot_date,
    s.seller_id,
    s.username,
    s.country_code,
    s.user_type,
    s.can_sell_via_hub,
    s.can_sell_sealed_with_ct_zero,
    s.game_id,
    s.listing_count,
    s.total_quantity,
    s.unique_blueprints,
    s.asking_total_cents,
    s.market_floor_cents,
    s.sole_seller_listings,
    s.sole_seller_asking_cents,
    s.top_items,
    s.refreshed_at
   FROM (public.cardtrader_seller_stock_daily s
     JOIN latest l ON ((s.snapshot_date = l.d)));


--
-- Name: cardtrader_seller_vacation; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.cardtrader_seller_vacation (
    provider text DEFAULT 'cardtrader'::text NOT NULL,
    seller_account_id text NOT NULL,
    seller_account_name text DEFAULT ''::text NOT NULL,
    on_vacation boolean DEFAULT false NOT NULL,
    listing_count integer DEFAULT 0 NOT NULL,
    first_vacation_at timestamp with time zone,
    last_vacation_at timestamp with time zone,
    last_active_at timestamp with time zone,
    last_seen_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT cardtrader_seller_vacation_listing_count_check CHECK ((listing_count >= 0))
);


--
-- Name: cardtrader_sold_daily; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.cardtrader_sold_daily (
    blueprint_id bigint NOT NULL,
    observed_day date NOT NULL,
    condition text NOT NULL,
    language text NOT NULL,
    reverse boolean DEFAULT false NOT NULL,
    first_edition boolean DEFAULT false NOT NULL,
    graded boolean DEFAULT false NOT NULL,
    median_pkn numeric NOT NULL,
    min_pkn numeric NOT NULL,
    max_pkn numeric NOT NULL,
    sold_qty integer DEFAULT 0 NOT NULL,
    listings integer DEFAULT 0 NOT NULL,
    graded_comments text[] DEFAULT '{}'::text[] NOT NULL,
    refreshed_at timestamp with time zone DEFAULT now() NOT NULL,
    sample_count integer DEFAULT 0 NOT NULL
);


--
-- Name: cardtrader_sold_daily_owner; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.cardtrader_sold_daily_owner (
    observed_day date NOT NULL,
    writer text DEFAULT 'pokoin-cardtrader-sold'::text NOT NULL,
    owned_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: cardtrader_sync_decisions; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.cardtrader_sync_decisions (
    seller_uid text NOT NULL,
    ct_product_id text NOT NULL,
    blueprint_id text DEFAULT ''::text NOT NULL,
    pokoin_card_id text DEFAULT ''::text NOT NULL,
    marketplace_game text DEFAULT 'pokemon'::text NOT NULL,
    card_name text DEFAULT ''::text NOT NULL,
    set_name text DEFAULT ''::text NOT NULL,
    card_image_url text DEFAULT ''::text NOT NULL,
    condition text DEFAULT 'NM'::text NOT NULL,
    language text DEFAULT 'EN'::text NOT NULL,
    ct_quantity integer DEFAULT 0 NOT NULL,
    ct_price_pkn numeric DEFAULT 0 NOT NULL,
    sealed boolean DEFAULT false NOT NULL,
    mismatch_kind text DEFAULT 'ct_only'::text NOT NULL,
    existing_listing_id uuid,
    decision text DEFAULT 'pending'::text NOT NULL,
    resolved_at timestamp with time zone,
    notified_event_id text DEFAULT ''::text NOT NULL,
    notified_at timestamp with time zone,
    first_seen_at timestamp with time zone DEFAULT now() NOT NULL,
    last_seen_at timestamp with time zone DEFAULT now() NOT NULL,
    decided_at timestamp with time zone,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT cardtrader_sync_decisions_decision_check CHECK ((decision = ANY (ARRAY['pending'::text, 'import_to_pokoin'::text, 'keep_ct_only'::text, 'remove_from_ct'::text]))),
    CONSTRAINT cardtrader_sync_decisions_mismatch_kind_check CHECK ((mismatch_kind = ANY (ARRAY['ct_only'::text, 'off_sale_on_pokoin'::text])))
);


--
-- Name: cardtrader_zero_picks; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.cardtrader_zero_picks (
    id bigint NOT NULL,
    seller_uid text NOT NULL,
    order_id text NOT NULL,
    order_code text DEFAULT ''::text NOT NULL,
    item_id text NOT NULL,
    line_key text DEFAULT ''::text NOT NULL,
    listing_id uuid NOT NULL,
    allocated_listing_id uuid,
    quantity integer NOT NULL,
    kind text NOT NULL,
    state text DEFAULT 'picked'::text NOT NULL,
    location_from text DEFAULT ''::text NOT NULL,
    card_id text DEFAULT ''::text NOT NULL,
    marketplace_game text DEFAULT ''::text NOT NULL,
    unit_cents integer,
    currency text DEFAULT ''::text NOT NULL,
    picked_at timestamp with time zone DEFAULT now() NOT NULL,
    undone_at timestamp with time zone,
    undo_of bigint,
    CONSTRAINT cardtrader_zero_picks_kind_check CHECK ((kind = ANY (ARRAY['finalize'::text, 'swap'::text]))),
    CONSTRAINT cardtrader_zero_picks_quantity_check CHECK ((quantity > 0)),
    CONSTRAINT cardtrader_zero_picks_state_check CHECK ((state = ANY (ARRAY['picked'::text, 'undone'::text])))
);


--
-- Name: cardtrader_zero_picks_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.cardtrader_zero_picks_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: cardtrader_zero_picks_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.cardtrader_zero_picks_id_seq OWNED BY public.cardtrader_zero_picks.id;


--
-- Name: channel_listing_links; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.channel_listing_links (
    channel text NOT NULL,
    listing_id uuid NOT NULL,
    seller_uid text NOT NULL,
    external_id text NOT NULL,
    last_qty integer,
    last_price_cents integer,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: channel_order_stock_applied; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.channel_order_stock_applied (
    channel text NOT NULL,
    seller_uid text NOT NULL,
    external_order_id text NOT NULL,
    line_key text NOT NULL,
    listing_id uuid NOT NULL,
    quantity integer NOT NULL,
    applied_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: channel_orders; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.channel_orders (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    seller_uid text NOT NULL,
    channel text NOT NULL,
    external_order_id text NOT NULL,
    status text DEFAULT ''::text NOT NULL,
    placed_at timestamp with time zone,
    buyer_name text DEFAULT ''::text NOT NULL,
    ship_to jsonb DEFAULT '{}'::jsonb NOT NULL,
    shipping_method text DEFAULT ''::text NOT NULL,
    total_cents bigint,
    currency text DEFAULT 'USD'::text NOT NULL,
    lines jsonb DEFAULT '[]'::jsonb NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: channel_price_rules; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.channel_price_rules (
    seller_uid text NOT NULL,
    channel text NOT NULL,
    percent_bp integer DEFAULT 0 NOT NULL,
    fixed_cents integer DEFAULT 0 NOT NULL,
    round_mode text DEFAULT 'cent'::text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT channel_price_rules_fixed_cents_check CHECK (((fixed_cents >= '-100000'::integer) AND (fixed_cents <= 100000))),
    CONSTRAINT channel_price_rules_percent_bp_check CHECK (((percent_bp >= '-5000'::integer) AND (percent_bp <= 20000))),
    CONSTRAINT channel_price_rules_round_mode_check CHECK ((round_mode = ANY (ARRAY['cent'::text, 'up_cent'::text, 'charm_99'::text])))
);


--
-- Name: channel_sync_jobs; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.channel_sync_jobs (
    id bigint NOT NULL,
    seller_uid text NOT NULL,
    channel text NOT NULL,
    kind text NOT NULL,
    listing_key text DEFAULT ''::text NOT NULL,
    status text DEFAULT 'pending'::text NOT NULL,
    skip_reason text,
    skip_count integer DEFAULT 0 NOT NULL,
    attempts integer DEFAULT 0 NOT NULL,
    available_at timestamp with time zone DEFAULT now() NOT NULL,
    lease_token uuid,
    lease_until timestamp with time zone,
    claimed_by uuid,
    claimed_kind text,
    result jsonb,
    last_error text,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    finished_at timestamp with time zone,
    CONSTRAINT channel_sync_jobs_kind_check CHECK ((kind = ANY (ARRAY['push_listing'::text, 'set_qty'::text, 'set_price'::text, 'pull_orders'::text, 'full_resync'::text]))),
    CONSTRAINT channel_sync_jobs_status_check CHECK ((status = ANY (ARRAY['pending'::text, 'claimed'::text, 'done'::text, 'skipped'::text, 'failed'::text, 'dead'::text])))
);


--
-- Name: channel_sync_jobs_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.channel_sync_jobs_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: channel_sync_jobs_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.channel_sync_jobs_id_seq OWNED BY public.channel_sync_jobs.id;


--
-- Name: cheapest_homepage_cache_blueprint; Type: VIEW; Schema: public; Owner: -
--

CREATE VIEW public.cheapest_homepage_cache_blueprint AS
 SELECT provider,
    blueprint_id,
    pokoin_card_id,
    cheapest_price_eur,
    cheapest_price_pkn,
    eligible_listing_count,
    eligible_quantity,
    sample_listing_id,
    sample_product_id,
    shipping_mode,
    seller_country_code,
    source_snapshot_at,
    updated_at
   FROM public.cardtrader_blueprint_listing_cache;


--
-- Name: expansion_languages; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.expansion_languages (
    expansion_id integer NOT NULL,
    language text NOT NULL,
    localized_name text NOT NULL,
    source text DEFAULT ''::text NOT NULL,
    source_id text DEFAULT ''::text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT expansion_languages_language_check CHECK ((language = ANY (ARRAY['en'::text, 'it'::text, 'fr'::text, 'de'::text, 'es'::text, 'jp'::text, 'pt'::text, 'nl'::text, 'pl'::text, 'ru'::text, 'ko'::text, 'zh'::text, 'zht'::text, 'id'::text, 'th'::text, 'vi'::text]))),
    CONSTRAINT expansion_languages_localized_check CHECK ((localized_name <> ''::text))
);


--
-- Name: expansion_release_languages; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.expansion_release_languages (
    expansion_id integer NOT NULL,
    language text NOT NULL,
    source text DEFAULT 'tcgdex'::text NOT NULL,
    source_id text DEFAULT ''::text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT expansion_release_languages_language_check CHECK ((language = ANY (ARRAY['EN'::text, 'IT'::text, 'FR'::text, 'DE'::text, 'ES'::text, 'PT'::text, 'NL'::text, 'PL'::text, 'RU'::text, 'JP'::text, 'KO'::text, 'ZH'::text, 'ZHT'::text, 'ID'::text, 'TH'::text, 'VI'::text])))
);


--
-- Name: flutter_debug_logs; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.flutter_debug_logs (
    id bigint NOT NULL,
    received_at timestamp with time zone DEFAULT now() NOT NULL,
    client_timestamp timestamp with time zone,
    session_id text NOT NULL,
    debug_user_uid text DEFAULT ''::text NOT NULL,
    client_user_id text DEFAULT ''::text NOT NULL,
    route_path text DEFAULT ''::text NOT NULL,
    browser_url text DEFAULT ''::text NOT NULL,
    event_name text NOT NULL,
    category text DEFAULT 'flutter'::text NOT NULL,
    payload jsonb DEFAULT '{}'::jsonb NOT NULL
);


--
-- Name: flutter_debug_logs_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.flutter_debug_logs_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: flutter_debug_logs_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.flutter_debug_logs_id_seq OWNED BY public.flutter_debug_logs.id;


--
-- Name: fx_rates_daily; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.fx_rates_daily (
    day date NOT NULL,
    base text DEFAULT 'EUR'::text NOT NULL,
    quote text NOT NULL,
    rate numeric NOT NULL,
    source text DEFAULT 'ecb'::text NOT NULL,
    loaded_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT fx_rates_daily_rate_check CHECK ((rate > (0)::numeric))
);


--
-- Name: google_merchant_products; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.google_merchant_products (
    listing_id text NOT NULL,
    currency text NOT NULL,
    offer_id text NOT NULL,
    seller_uid text DEFAULT ''::text NOT NULL,
    card_id text DEFAULT ''::text NOT NULL,
    status text NOT NULL,
    reason_code text DEFAULT ''::text NOT NULL,
    price_amount text DEFAULT ''::text NOT NULL,
    price_currency text DEFAULT ''::text NOT NULL,
    google_name text DEFAULT ''::text NOT NULL,
    last_error text DEFAULT ''::text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: limitless_marketplace_expansion_blueprints; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.limitless_marketplace_expansion_blueprints (
    expansion_key text CONSTRAINT limitless_marketplace_expansion_blueprin_expansion_key_not_null NOT NULL,
    blueprint_id bigint CONSTRAINT limitless_marketplace_expansion_blueprint_blueprint_id_not_null NOT NULL,
    card_name text NOT NULL,
    collector_number text DEFAULT ''::text CONSTRAINT limitless_marketplace_expansion_bluep_collector_number_not_null NOT NULL,
    normalized_collector_number text DEFAULT ''::text CONSTRAINT limitless_marketplace_expan_normalized_collector_numbe_not_null NOT NULL,
    set_code text DEFAULT ''::text NOT NULL,
    limitless_card_key text DEFAULT ''::text CONSTRAINT limitless_marketplace_expansion_blu_limitless_card_key_not_null NOT NULL,
    limitless_card_name text DEFAULT ''::text CONSTRAINT limitless_marketplace_expansion_bl_limitless_card_name_not_null NOT NULL,
    source_card_id text DEFAULT ''::text CONSTRAINT limitless_marketplace_expansion_bluepri_source_card_id_not_null NOT NULL,
    source_url text DEFAULT ''::text NOT NULL,
    match_confidence numeric DEFAULT 1 CONSTRAINT limitless_marketplace_expansion_bluep_match_confidence_not_null NOT NULL,
    match_reason text DEFAULT ''::text CONSTRAINT limitless_marketplace_expansion_blueprint_match_reason_not_null NOT NULL,
    raw_metadata jsonb DEFAULT '{}'::jsonb CONSTRAINT limitless_marketplace_expansion_blueprint_raw_metadata_not_null NOT NULL,
    source text DEFAULT 'limitless'::text NOT NULL,
    source_updated_at timestamp with time zone,
    imported_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    ct_id bigint,
    card_id bigint GENERATED ALWAYS AS ((blueprint_id * 2)) STORED,
    CONSTRAINT limitless_marketplace_expansion_blueprin_match_confidence_check CHECK (((match_confidence >= (0)::numeric) AND (match_confidence <= (1)::numeric)))
);


--
-- Name: limitless_marketplace_expansions; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.limitless_marketplace_expansions (
    expansion_key text NOT NULL,
    pokoin_expansion_name text NOT NULL,
    pokoin_expansion_code text DEFAULT ''::text NOT NULL,
    normalized_pokoin_expansion_name text CONSTRAINT limitless_marketplace_expan_normalized_pokoin_expansio_not_null NOT NULL,
    limitless_expansion_name text CONSTRAINT limitless_marketplace_expansi_limitless_expansion_name_not_null NOT NULL,
    limitless_expansion_code text DEFAULT ''::text CONSTRAINT limitless_marketplace_expansi_limitless_expansion_code_not_null NOT NULL,
    normalized_limitless_expansion_name text CONSTRAINT limitless_marketplace_expan_normalized_limitless_expan_not_null NOT NULL,
    aliases text[] DEFAULT '{}'::text[] NOT NULL,
    raw_metadata jsonb DEFAULT '{}'::jsonb NOT NULL,
    source text DEFAULT 'limitless'::text NOT NULL,
    source_url text DEFAULT ''::text NOT NULL,
    source_updated_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: limitless_players; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.limitless_players (
    player_id text NOT NULL,
    display_name text NOT NULL,
    country text,
    raw jsonb DEFAULT '{}'::jsonb NOT NULL,
    source text DEFAULT 'limitless'::text NOT NULL,
    first_seen_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    game_id text DEFAULT 'pokemon'::text NOT NULL
);


--
-- Name: limitless_public_cards; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.limitless_public_cards (
    card_id text NOT NULL,
    set_code text NOT NULL,
    set_name text,
    collector_number text NOT NULL,
    normalized_number text NOT NULL,
    name text NOT NULL,
    supertype text,
    card_type text,
    hp integer,
    rarity text,
    usd_price numeric(10,2),
    eur_price numeric(10,2),
    scan_key text,
    marketplace_card_id bigint,
    source_url text,
    raw jsonb DEFAULT '{}'::jsonb NOT NULL,
    imported_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    game_id text DEFAULT 'pokemon'::text NOT NULL,
    marketplace_path text,
    image_url text
);


--
-- Name: limitless_public_deck_core_cards; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.limitless_public_deck_core_cards (
    deck_id text NOT NULL,
    card_key text NOT NULL,
    display_name text NOT NULL,
    count numeric(6,2),
    inclusion_share numeric(7,3),
    set_code text,
    collector_number text,
    source_url text,
    raw jsonb DEFAULT '{}'::jsonb NOT NULL,
    imported_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    game_id text DEFAULT 'pokemon'::text NOT NULL
);


--
-- Name: limitless_public_deck_players; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.limitless_public_deck_players (
    deck_id text NOT NULL,
    player_id text NOT NULL,
    player_name text NOT NULL,
    country text,
    rank integer,
    points integer DEFAULT 0 NOT NULL,
    source_url text,
    raw jsonb DEFAULT '{}'::jsonb NOT NULL,
    imported_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    game_id text DEFAULT 'pokemon'::text NOT NULL
);


--
-- Name: limitless_public_deck_results; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.limitless_public_deck_results (
    deck_id text NOT NULL,
    tournament_id text NOT NULL,
    tournament_name text NOT NULL,
    tournament_date date,
    format text,
    "placing" integer NOT NULL,
    placing_label text,
    variant text,
    player_id text,
    player_name text NOT NULL,
    decklist_id text,
    source_url text,
    raw jsonb DEFAULT '{}'::jsonb NOT NULL,
    imported_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    game_id text DEFAULT 'pokemon'::text NOT NULL
);


--
-- Name: limitless_public_decklist_cards; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.limitless_public_decklist_cards (
    decklist_id text NOT NULL,
    card_key text NOT NULL,
    card_name text NOT NULL,
    count numeric(6,2) NOT NULL,
    section text DEFAULT 'main'::text NOT NULL,
    set_code text,
    collector_number text,
    source_url text,
    raw jsonb DEFAULT '{}'::jsonb NOT NULL,
    imported_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    game_id text DEFAULT 'pokemon'::text NOT NULL
);


--
-- Name: limitless_public_decklists; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.limitless_public_decklists (
    decklist_id text NOT NULL,
    tournament_id text,
    tournament_name text,
    tournament_date date,
    deck_id text,
    deck_name text,
    player_id text,
    player_name text,
    country text,
    "placing" integer,
    format text,
    lang text DEFAULT 'en'::text NOT NULL,
    is_jp boolean DEFAULT false NOT NULL,
    price_usd numeric(10,2),
    price_eur numeric(10,2),
    source_url text,
    raw jsonb DEFAULT '{}'::jsonb NOT NULL,
    imported_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    game_id text DEFAULT 'pokemon'::text NOT NULL
);


--
-- Name: limitless_public_decks; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.limitless_public_decks (
    deck_id text NOT NULL,
    name text NOT NULL,
    format text,
    format_label text,
    rank integer,
    points integer DEFAULT 0 NOT NULL,
    share numeric(7,3) DEFAULT 0 NOT NULL,
    earnings_text text,
    total_points integer,
    regional_top8 integer,
    regional_wins integer,
    international_top8 integer,
    international_wins integer,
    variants jsonb DEFAULT '[]'::jsonb NOT NULL,
    raw jsonb DEFAULT '{}'::jsonb NOT NULL,
    source text DEFAULT 'limitless-public'::text NOT NULL,
    source_url text,
    source_fetched_at timestamp with time zone,
    imported_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    game_id text DEFAULT 'pokemon'::text NOT NULL
);


--
-- Name: limitless_public_meta; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.limitless_public_meta (
    key text NOT NULL,
    value jsonb DEFAULT '{}'::jsonb NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    game_id text DEFAULT 'pokemon'::text NOT NULL
);


--
-- Name: limitless_public_posts; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.limitless_public_posts (
    slug text NOT NULL,
    title text NOT NULL,
    excerpt text,
    author text,
    published_date date,
    thumbnail_key text,
    source_url text,
    raw jsonb DEFAULT '{}'::jsonb NOT NULL,
    imported_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    game_id text DEFAULT 'pokemon'::text NOT NULL
);


--
-- Name: limitless_public_sets; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.limitless_public_sets (
    set_code text NOT NULL,
    name text NOT NULL,
    era text,
    release_date date,
    card_count integer DEFAULT 0 NOT NULL,
    playability_pct numeric(6,2),
    usd_total numeric(12,2),
    eur_total numeric(12,2),
    symbol_key text,
    source_url text,
    raw jsonb DEFAULT '{}'::jsonb NOT NULL,
    imported_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    game_id text DEFAULT 'pokemon'::text NOT NULL
);


--
-- Name: limitless_public_tools; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.limitless_public_tools (
    tool_id text NOT NULL,
    name text NOT NULL,
    blurb text,
    image_key text,
    source_url text,
    raw jsonb DEFAULT '{}'::jsonb NOT NULL,
    imported_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    game_id text DEFAULT 'pokemon'::text NOT NULL
);


--
-- Name: limitless_public_tournament_standings; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.limitless_public_tournament_standings (
    tournament_id text NOT NULL,
    "placing" integer NOT NULL,
    player_id text,
    player_name text NOT NULL,
    country text,
    deck_id text,
    deck_name text,
    variant text,
    decklist_id text,
    source_url text,
    raw jsonb DEFAULT '{}'::jsonb NOT NULL,
    imported_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    game_id text DEFAULT 'pokemon'::text NOT NULL
);


--
-- Name: limitless_public_tournaments; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.limitless_public_tournaments (
    tournament_id text NOT NULL,
    name text NOT NULL,
    country text,
    country_name text,
    format text,
    format_label text,
    tournament_date date,
    player_count integer DEFAULT 0 NOT NULL,
    winner_player_id text,
    winner_name text,
    winner_country text,
    source text DEFAULT 'limitless-public'::text NOT NULL,
    source_url text,
    raw jsonb DEFAULT '{}'::jsonb NOT NULL,
    source_fetched_at timestamp with time zone,
    imported_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    game_id text DEFAULT 'pokemon'::text NOT NULL
);


--
-- Name: marketplace_account_dates; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_account_dates (
    created_at timestamp with time zone NOT NULL,
    last_sign_in_at timestamp with time zone,
    provider_ids text[] DEFAULT '{}'::text[] NOT NULL,
    email_verified boolean DEFAULT false NOT NULL,
    disabled boolean DEFAULT false NOT NULL,
    synced_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_ambassador_contributions; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_ambassador_contributions (
    id bigint NOT NULL,
    email text NOT NULL,
    mission text NOT NULL,
    note text DEFAULT ''::text NOT NULL,
    link text DEFAULT ''::text NOT NULL,
    verified_at timestamp with time zone DEFAULT now() NOT NULL,
    verified_by text DEFAULT ''::text NOT NULL,
    CONSTRAINT marketplace_ambassador_contributions_mission_check CHECK ((mission = ANY (ARRAY['content'::text, 'bug_report'::text, 'seller_onboard'::text, 'community_event'::text, 'feedback'::text])))
);


--
-- Name: marketplace_ambassador_contributions_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.marketplace_ambassador_contributions_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: marketplace_ambassador_contributions_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.marketplace_ambassador_contributions_id_seq OWNED BY public.marketplace_ambassador_contributions.id;


--
-- Name: marketplace_artist_debug_skips; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_artist_debug_skips (
    id bigint NOT NULL,
    blueprint_id bigint NOT NULL,
    debug_uid text DEFAULT ''::text NOT NULL,
    debug_email text DEFAULT ''::text NOT NULL,
    debug_username text DEFAULT ''::text NOT NULL,
    reason text DEFAULT ''::text NOT NULL,
    skipped_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_artist_debug_skips_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.marketplace_artist_debug_skips_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: marketplace_artist_debug_skips_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.marketplace_artist_debug_skips_id_seq OWNED BY public.marketplace_artist_debug_skips.id;


--
-- Name: marketplace_artist_profiles; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_artist_profiles (
    normalized_artist text NOT NULL,
    display_name text DEFAULT ''::text NOT NULL,
    summary text DEFAULT ''::text NOT NULL,
    bio text DEFAULT ''::text NOT NULL,
    profile_image_url text DEFAULT ''::text NOT NULL,
    profile_image_cdn_url text DEFAULT ''::text NOT NULL,
    profile_image_object_key text DEFAULT ''::text NOT NULL,
    pocketmonsters_url text DEFAULT ''::text NOT NULL,
    pocketmonsters_id text DEFAULT ''::text NOT NULL,
    bulbapedia_url text DEFAULT ''::text NOT NULL,
    bulbapedia_title text DEFAULT ''::text NOT NULL,
    source_name text DEFAULT ''::text NOT NULL,
    source_url text DEFAULT ''::text NOT NULL,
    source_attribution jsonb DEFAULT '{}'::jsonb NOT NULL,
    fetched_at timestamp with time zone,
    raw_metadata jsonb DEFAULT '{}'::jsonb NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_artist_summary; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_artist_summary (
    normalized_artist text NOT NULL,
    artist text,
    illustrator text,
    artist_slug text,
    artist_card_count integer DEFAULT 0 NOT NULL,
    visible_card_count integer DEFAULT 0 NOT NULL,
    profile_display_name text,
    profile_image_url text,
    image_url text,
    cover_name text,
    art_shade text,
    refreshed_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_associates; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_associates (
    email text NOT NULL,
    role text DEFAULT 'associate'::text NOT NULL,
    display_name text DEFAULT ''::text NOT NULL,
    share_pct numeric DEFAULT 100 NOT NULL,
    royalty_pct numeric DEFAULT 3 NOT NULL,
    window_start timestamp with time zone DEFAULT date_trunc('day'::text, now()) NOT NULL,
    window_end timestamp with time zone NOT NULL,
    active boolean DEFAULT true NOT NULL,
    firebase_uid text DEFAULT ''::text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    city text DEFAULT ''::text NOT NULL,
    CONSTRAINT marketplace_associates_royalty_pct_check CHECK (((royalty_pct >= (0)::numeric) AND (royalty_pct <= (100)::numeric))),
    CONSTRAINT marketplace_associates_share_pct_check CHECK (((share_pct >= (0)::numeric) AND (share_pct <= (100)::numeric)))
);


--
-- Name: marketplace_blueprint_artists; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_blueprint_artists (
    blueprint_id bigint NOT NULL,
    artist text NOT NULL,
    illustrator text NOT NULL,
    normalized_artist text NOT NULL,
    source text NOT NULL,
    source_card_id text DEFAULT ''::text NOT NULL,
    source_url text DEFAULT ''::text NOT NULL,
    confidence numeric DEFAULT 0 NOT NULL,
    match_reason text DEFAULT ''::text NOT NULL,
    matched_at timestamp with time zone DEFAULT now() NOT NULL,
    raw_metadata jsonb DEFAULT '{}'::jsonb NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    artist_card_count integer DEFAULT 0 NOT NULL,
    ct_id bigint,
    card_id bigint GENERATED ALWAYS AS ((blueprint_id * 2)) STORED,
    CONSTRAINT marketplace_blueprint_artists_confidence_check CHECK (((confidence >= (0)::numeric) AND (confidence <= (1)::numeric)))
);


--
-- Name: marketplace_blueprint_classification_overrides; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_blueprint_classification_overrides (
    blueprint_id bigint CONSTRAINT marketplace_blueprint_classification_over_blueprint_id_not_null NOT NULL,
    item_kind text DEFAULT 'single'::text CONSTRAINT marketplace_blueprint_classification_overrid_item_kind_not_null NOT NULL,
    product_type text DEFAULT 'card'::text CONSTRAINT marketplace_blueprint_classification_over_product_type_not_null NOT NULL,
    source text DEFAULT ''::text NOT NULL,
    reason text DEFAULT ''::text NOT NULL,
    debug_uid text DEFAULT ''::text CONSTRAINT marketplace_blueprint_classification_overrid_debug_uid_not_null NOT NULL,
    debug_email text DEFAULT ''::text CONSTRAINT marketplace_blueprint_classification_overr_debug_email_not_null NOT NULL,
    debug_username text DEFAULT ''::text CONSTRAINT marketplace_blueprint_classification_ov_debug_username_not_null NOT NULL,
    created_at timestamp with time zone DEFAULT now() CONSTRAINT marketplace_blueprint_classification_overri_created_at_not_null NOT NULL,
    updated_at timestamp with time zone DEFAULT now() CONSTRAINT marketplace_blueprint_classification_overri_updated_at_not_null NOT NULL,
    CONSTRAINT marketplace_blueprint_classification_overrides_item_kind_check CHECK ((item_kind = ANY (ARRAY['single'::text, 'product'::text])))
);


--
-- Name: marketplace_blueprint_price_summary; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_blueprint_price_summary (
    blueprint_id bigint NOT NULL,
    listed_quantity integer DEFAULT 0 NOT NULL,
    active_listing_count integer DEFAULT 0 CONSTRAINT marketplace_blueprint_price_summa_active_listing_count_not_null NOT NULL,
    lowest_ask_pkn numeric,
    median_ask_pkn numeric,
    average_ask_pkn numeric,
    highest_ask_pkn numeric,
    observation_count integer DEFAULT 0 NOT NULL,
    last_observed_price_pkn numeric,
    source_counts jsonb DEFAULT '{}'::jsonb NOT NULL,
    refreshed_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_blueprint_tcg_metadata; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_blueprint_tcg_metadata (
    blueprint_id bigint NOT NULL,
    category text DEFAULT ''::text NOT NULL,
    set_id text DEFAULT ''::text NOT NULL,
    set_name text DEFAULT ''::text NOT NULL,
    set_logo_url text DEFAULT ''::text NOT NULL,
    set_symbol_url text DEFAULT ''::text NOT NULL,
    set_official_card_count integer,
    set_total_card_count integer,
    set_metadata jsonb DEFAULT '{}'::jsonb NOT NULL,
    variants jsonb DEFAULT '{}'::jsonb NOT NULL,
    types jsonb DEFAULT '[]'::jsonb NOT NULL,
    hp integer,
    stage text DEFAULT ''::text NOT NULL,
    evolve_from text DEFAULT ''::text NOT NULL,
    attacks jsonb DEFAULT '[]'::jsonb NOT NULL,
    abilities jsonb DEFAULT '[]'::jsonb NOT NULL,
    weaknesses jsonb DEFAULT '[]'::jsonb NOT NULL,
    resistances jsonb DEFAULT '[]'::jsonb NOT NULL,
    retreat integer,
    description text DEFAULT ''::text NOT NULL,
    flavor_text text DEFAULT ''::text NOT NULL,
    regulation_mark text DEFAULT ''::text NOT NULL,
    legal jsonb DEFAULT '{}'::jsonb NOT NULL,
    source text DEFAULT 'tcgdex'::text NOT NULL,
    source_card_id text DEFAULT ''::text NOT NULL,
    source_url text DEFAULT ''::text NOT NULL,
    confidence numeric DEFAULT 0 NOT NULL,
    match_reason text DEFAULT ''::text NOT NULL,
    matched_at timestamp with time zone DEFAULT now() NOT NULL,
    source_updated_at timestamp with time zone,
    raw_metadata jsonb DEFAULT '{}'::jsonb NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    ct_id bigint,
    card_id bigint GENERATED ALWAYS AS ((blueprint_id * 2)) STORED,
    CONSTRAINT marketplace_blueprint_tcg_metadata_confidence_check CHECK (((confidence >= (0)::numeric) AND (confidence <= (1)::numeric)))
);


--
-- Name: marketplace_buy_order_fills; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_buy_order_fills (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    buy_order_id uuid NOT NULL,
    listing_id uuid NOT NULL,
    seller_uid text NOT NULL,
    quantity integer NOT NULL,
    price_pkn numeric NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    seller_message text DEFAULT ''::text NOT NULL,
    CONSTRAINT marketplace_buy_order_fills_quantity_check CHECK ((quantity > 0)),
    CONSTRAINT marketplace_buy_order_fills_seller_message_length CHECK ((char_length(seller_message) <= 240))
);


--
-- Name: marketplace_buy_orders; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_buy_orders (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    buyer_uid text NOT NULL,
    buyer_name text DEFAULT ''::text NOT NULL,
    marketplace_game text DEFAULT 'pokemon'::text NOT NULL,
    card_id text NOT NULL,
    condition text NOT NULL,
    language text NOT NULL,
    reverse boolean DEFAULT false NOT NULL,
    first_edition boolean DEFAULT false NOT NULL,
    price_pkn numeric NOT NULL,
    quantity integer NOT NULL,
    expires_at timestamp with time zone,
    status text DEFAULT 'open'::text NOT NULL,
    card_name text DEFAULT ''::text NOT NULL,
    card_image_url text DEFAULT ''::text NOT NULL,
    set_name text DEFAULT ''::text NOT NULL,
    collector_number text DEFAULT ''::text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT marketplace_buy_orders_condition_check CHECK ((condition = ANY (ARRAY['NM'::text, 'SP'::text, 'MP'::text, 'PL'::text, 'Poor'::text]))),
    CONSTRAINT marketplace_buy_orders_price_pkn_check CHECK ((price_pkn > (0)::numeric)),
    CONSTRAINT marketplace_buy_orders_quantity_check CHECK (((quantity >= 1) AND (quantity <= 10))),
    CONSTRAINT marketplace_buy_orders_status_check CHECK ((status = ANY (ARRAY['open'::text, 'cancelled'::text])))
);


--
-- Name: marketplace_card_cart_analytics; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_card_cart_analytics (
    blueprint_id bigint NOT NULL,
    cart_holder_count integer DEFAULT 0 NOT NULL,
    first_added_at timestamp with time zone,
    last_added_at timestamp with time zone,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT marketplace_card_cart_analytics_cart_holder_count_check CHECK ((cart_holder_count >= 0))
);


--
-- Name: marketplace_card_cart_users; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_card_cart_users (
    blueprint_id bigint NOT NULL,
    holder_key text NOT NULL,
    added_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_card_daily_median; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_card_daily_median (
    card_id bigint NOT NULL,
    last_day date,
    last_median_pkn numeric NOT NULL,
    refreshed_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_card_events; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_card_events (
    id bigint NOT NULL,
    card_id bigint NOT NULL,
    user_uid text,
    event_type text NOT NULL,
    weight numeric DEFAULT 1 NOT NULL,
    metadata jsonb DEFAULT '{}'::jsonb NOT NULL,
    occurred_at timestamp with time zone DEFAULT now() NOT NULL,
    ct_id bigint,
    CONSTRAINT marketplace_card_events_event_type_check CHECK ((event_type = ANY (ARRAY['view'::text, 'search'::text, 'click'::text, 'reserve'::text, 'cart_add'::text, 'sale'::text])))
);


--
-- Name: marketplace_card_events_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.marketplace_card_events_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: marketplace_card_events_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.marketplace_card_events_id_seq OWNED BY public.marketplace_card_events.id;


--
-- Name: marketplace_card_name_translations; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_card_name_translations (
    language text NOT NULL,
    name text NOT NULL,
    localized_name text NOT NULL,
    normalized_localized_name text CONSTRAINT marketplace_card_name_transl_normalized_localized_name_not_null NOT NULL,
    compact_localized_name text CONSTRAINT marketplace_card_name_translati_compact_localized_name_not_null NOT NULL,
    localized_name_tokens text[] DEFAULT '{}'::text[] CONSTRAINT marketplace_card_name_translatio_localized_name_tokens_not_null NOT NULL,
    source text DEFAULT 'tcgdex'::text NOT NULL,
    source_card_id text,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_card_names; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_card_names (
    name text NOT NULL,
    normalized_name text NOT NULL,
    compact_name text NOT NULL,
    emoji text DEFAULT ''::text NOT NULL,
    name_tokens text[] DEFAULT '{}'::text[] NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_card_nickname_hits; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_card_nickname_hits (
    card_id bigint NOT NULL,
    nickname text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_card_nicknames; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_card_nicknames (
    nickname text NOT NULL,
    normalized_nickname text NOT NULL,
    compact_nickname text NOT NULL,
    card_name text NOT NULL,
    expansion_name text DEFAULT ''::text NOT NULL,
    card_number text DEFAULT ''::text NOT NULL,
    notes text DEFAULT ''::text NOT NULL,
    source text DEFAULT 'tcg_shortnames'::text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_card_ocr; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_card_ocr (
    card_id text NOT NULL,
    leftover_id bigint NOT NULL,
    name text,
    set_name text,
    card_number text,
    text text NOT NULL,
    junk boolean DEFAULT false NOT NULL,
    ok boolean DEFAULT true NOT NULL,
    engine text,
    crop text,
    line_count integer,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_card_pipeline_notes; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_card_pipeline_notes (
    blueprint_id bigint NOT NULL,
    facet text NOT NULL,
    reason text NOT NULL,
    detail text DEFAULT ''::text NOT NULL,
    noted_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT marketplace_card_pipeline_notes_facet_check CHECK ((facet = ANY (ARRAY['ocr'::text, 'artist'::text, 'layout'::text, 'cm_link'::text])))
);


--
-- Name: marketplace_card_tiles; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_card_tiles (
    card_id text NOT NULL,
    payload jsonb NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_card_url_hash4; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_card_url_hash4 (
    card_id bigint NOT NULL,
    hash4 smallint NOT NULL,
    url_stem text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT marketplace_card_url_hash4_hash4_check CHECK (((hash4 >= 0) AND (hash4 <= 15)))
);


--
-- Name: marketplace_card_urls; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_card_urls (
    card_id bigint NOT NULL,
    language text DEFAULT 'en'::text NOT NULL,
    canonical_slug text NOT NULL,
    canonical_slug_normalized text NOT NULL,
    canonical_path text NOT NULL,
    canonical_path_normalized text NOT NULL,
    rarity text DEFAULT 'Card'::text NOT NULL,
    name text NOT NULL,
    card_number text DEFAULT ''::text NOT NULL,
    set_name text DEFAULT 'Pokemon'::text NOT NULL,
    item_kind text DEFAULT 'single'::text NOT NULL,
    product_type text DEFAULT 'card'::text NOT NULL,
    is_unique boolean DEFAULT true NOT NULL,
    duplicate_group_size integer DEFAULT 1 NOT NULL,
    duplicate_keys jsonb DEFAULT '[]'::jsonb NOT NULL,
    source_projected_at timestamp with time zone,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    ct_id bigint NOT NULL,
    public_number bigint GENERATED ALWAYS AS (card_id) STORED,
    CONSTRAINT marketplace_card_urls_canonical_path_check CHECK ((canonical_path <> ''::text)),
    CONSTRAINT marketplace_card_urls_canonical_path_normalized_check CHECK ((canonical_path_normalized <> ''::text)),
    CONSTRAINT marketplace_card_urls_canonical_slug_check CHECK ((canonical_slug <> ''::text)),
    CONSTRAINT marketplace_card_urls_canonical_slug_normalized_check CHECK ((canonical_slug_normalized <> ''::text)),
    CONSTRAINT marketplace_card_urls_duplicate_group_size_check CHECK ((duplicate_group_size >= 1))
);


--
-- Name: marketplace_card_variations; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_card_variations (
    card_id bigint NOT NULL,
    variation_key text NOT NULL,
    label text NOT NULL,
    source_text text DEFAULT ''::text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    ct_id bigint
);


--
-- Name: marketplace_card_versions; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_card_versions (
    card_id bigint NOT NULL,
    name text NOT NULL,
    source_name text DEFAULT ''::text NOT NULL,
    display_name text DEFAULT ''::text NOT NULL,
    canonical_name text DEFAULT ''::text NOT NULL,
    expansion_name text NOT NULL,
    expansion_number text NOT NULL,
    expansion_number_int integer,
    product_variant text DEFAULT ''::text NOT NULL,
    blueprint_id bigint,
    image_url text,
    cdn_image_url text,
    preview_image_url text,
    homepage_image_url text,
    product_type text DEFAULT 'card'::text NOT NULL,
    trainer_name text DEFAULT ''::text NOT NULL,
    card_palette jsonb DEFAULT '{}'::jsonb NOT NULL,
    emoji text DEFAULT ''::text NOT NULL,
    projected_at timestamp with time zone DEFAULT now() NOT NULL,
    ct_id bigint NOT NULL
);


--
-- Name: marketplace_card_watchlist_analytics; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_card_watchlist_analytics (
    blueprint_id bigint NOT NULL,
    watchlist_count integer DEFAULT 0 NOT NULL,
    first_watchlisted_at timestamp with time zone,
    last_watchlisted_at timestamp with time zone,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT marketplace_card_watchlist_analytics_watchlist_count_check CHECK ((watchlist_count >= 0))
);


--
-- Name: marketplace_card_watchlist_users; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_card_watchlist_users (
    blueprint_id bigint NOT NULL,
    user_uid text NOT NULL,
    added_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_card_weights; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_card_weights (
    card_id text NOT NULL,
    ct_id bigint,
    sold_1d integer DEFAULT 0 NOT NULL,
    sold_7d integer DEFAULT 0 NOT NULL,
    sold_qty_7d integer DEFAULT 0 NOT NULL,
    new_1d integer DEFAULT 0 NOT NULL,
    new_7d integer DEFAULT 0 NOT NULL,
    listed_now integer DEFAULT 0 NOT NULL,
    native_listed integer DEFAULT 0 NOT NULL,
    native_sold_7d integer DEFAULT 0 NOT NULL,
    native_new_7d integer DEFAULT 0 NOT NULL,
    ct_sold_7d integer DEFAULT 0 NOT NULL,
    ct_new_7d integer DEFAULT 0 NOT NULL,
    hot_score_24h numeric DEFAULT 0 NOT NULL,
    catalog_search_weight numeric DEFAULT 0 NOT NULL,
    combined_weight numeric DEFAULT 0 NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    sold_value_eur_7d numeric DEFAULT 0 NOT NULL,
    median_sold_eur numeric,
    sell_through numeric DEFAULT 0 NOT NULL,
    days_of_supply numeric,
    demand_score numeric DEFAULT 0 NOT NULL,
    best_seller_score numeric DEFAULT 0 NOT NULL,
    featured_score numeric DEFAULT 0 NOT NULL,
    listed_qty_now integer DEFAULT 0 NOT NULL,
    popular_score numeric DEFAULT 0 NOT NULL
);


--
-- Name: marketplace_cards; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_cards (
    card_id bigint NOT NULL,
    name text NOT NULL,
    source_name text DEFAULT ''::text NOT NULL,
    display_name text DEFAULT ''::text NOT NULL,
    canonical_name text DEFAULT ''::text NOT NULL,
    version text,
    product_variant text DEFAULT ''::text NOT NULL,
    image_url text,
    cdn_image_url text,
    preview_image_url text,
    homepage_image_url text,
    set_name text DEFAULT 'Pokemon'::text NOT NULL,
    rarity text DEFAULT 'Card'::text NOT NULL,
    card_type text DEFAULT 'Trading card'::text NOT NULL,
    card_number text DEFAULT ''::text NOT NULL,
    is_holo boolean DEFAULT false NOT NULL,
    is_foil boolean DEFAULT false NOT NULL,
    item_kind text DEFAULT 'single'::text NOT NULL,
    product_type text DEFAULT 'card'::text NOT NULL,
    trainer_name text DEFAULT ''::text NOT NULL,
    card_palette jsonb DEFAULT '{}'::jsonb NOT NULL,
    emoji text DEFAULT ''::text NOT NULL,
    imported_at timestamp with time zone,
    projected_at timestamp with time zone DEFAULT now() NOT NULL,
    ct_id bigint NOT NULL,
    rarity_kind text DEFAULT ''::text NOT NULL,
    CONSTRAINT marketplace_cards_item_kind_check CHECK ((item_kind = ANY (ARRAY['single'::text, 'product'::text]))),
    CONSTRAINT marketplace_cards_rarity_kind_check CHECK ((rarity_kind = ANY (ARRAY[''::text, 'rainbow'::text, 'gold'::text, 'ghost'::text])))
);


--
-- Name: marketplace_cardtrader_1dr_assets; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_cardtrader_1dr_assets (
    seller_uid text NOT NULL,
    ct_product_id text NOT NULL,
    blueprint_id text DEFAULT ''::text NOT NULL,
    card_id text DEFAULT ''::text NOT NULL,
    card_name text DEFAULT ''::text NOT NULL,
    set_name text DEFAULT ''::text NOT NULL,
    collector_number text DEFAULT ''::text NOT NULL,
    card_image_url text DEFAULT ''::text NOT NULL,
    condition text DEFAULT ''::text NOT NULL,
    language text DEFAULT ''::text NOT NULL,
    reverse boolean DEFAULT false NOT NULL,
    first_edition boolean DEFAULT false NOT NULL,
    signed boolean DEFAULT false NOT NULL,
    altered boolean DEFAULT false NOT NULL,
    graded boolean DEFAULT false NOT NULL,
    quantity integer DEFAULT 0 NOT NULL,
    price_pkn numeric DEFAULT 0 NOT NULL,
    last_seen_at timestamp with time zone DEFAULT now() NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT marketplace_cardtrader_1dr_assets_price_pkn_check CHECK ((price_pkn >= (0)::numeric)),
    CONSTRAINT marketplace_cardtrader_1dr_assets_quantity_check CHECK (((quantity >= 0) AND (quantity <= 999999)))
);


--
-- Name: marketplace_cardtrader_consolidations; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_cardtrader_consolidations (
    seller_uid text NOT NULL,
    kept_product_id text NOT NULL,
    opened_at timestamp with time zone DEFAULT now() NOT NULL,
    closed_at timestamp with time zone
);


--
-- Name: marketplace_cardtrader_import_jobs; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_cardtrader_import_jobs (
    job_id text NOT NULL,
    game text NOT NULL,
    mode text NOT NULL,
    status text DEFAULT 'queued'::text NOT NULL,
    requested_by_uid text DEFAULT ''::text NOT NULL,
    requested_by_email text DEFAULT ''::text NOT NULL,
    requested_by_username text DEFAULT ''::text CONSTRAINT marketplace_cardtrader_import_jo_requested_by_username_not_null NOT NULL,
    request_payload jsonb DEFAULT '{}'::jsonb NOT NULL,
    worker_id text DEFAULT ''::text NOT NULL,
    attempt_count integer DEFAULT 0 NOT NULL,
    progress jsonb DEFAULT '{}'::jsonb NOT NULL,
    summary jsonb DEFAULT '{}'::jsonb NOT NULL,
    error_message text DEFAULT ''::text NOT NULL,
    requested_at timestamp with time zone DEFAULT now() NOT NULL,
    started_at timestamp with time zone,
    heartbeat_at timestamp with time zone,
    finished_at timestamp with time zone,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT marketplace_cardtrader_import_jobs_mode_check CHECK ((mode = ANY (ARRAY['dry_run'::text, 'apply'::text]))),
    CONSTRAINT marketplace_cardtrader_import_jobs_status_check CHECK ((status = ANY (ARRAY['queued'::text, 'running'::text, 'succeeded'::text, 'failed'::text, 'cancelled'::text])))
);


--
-- Name: marketplace_cardtrader_product_links; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_cardtrader_product_links (
    seller_uid text NOT NULL,
    ct_product_id text NOT NULL,
    listing_id uuid NOT NULL,
    blueprint_id text DEFAULT ''::text NOT NULL,
    last_ct_quantity integer DEFAULT 0 NOT NULL,
    last_seen_at timestamp with time zone DEFAULT now() NOT NULL,
    origin text DEFAULT 'import'::text NOT NULL,
    missing_from_ct boolean DEFAULT false NOT NULL,
    unresolved_reason text DEFAULT ''::text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT marketplace_cardtrader_product_links_origin_check CHECK ((origin = ANY (ARRAY['import'::text, 'push'::text, 'match'::text])))
);


--
-- Name: marketplace_cardtrader_seller_sync; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_cardtrader_seller_sync (
    seller_uid text NOT NULL,
    last_sync_at timestamp with time zone,
    last_sync_ok boolean DEFAULT false NOT NULL,
    last_sync_incomplete boolean DEFAULT false CONSTRAINT marketplace_cardtrader_seller_syn_last_sync_incomplete_not_null NOT NULL,
    last_sync_error text DEFAULT ''::text NOT NULL,
    last_sync_summary jsonb DEFAULT '{}'::jsonb NOT NULL,
    last_complete_export_at timestamp with time zone,
    last_export_product_count integer DEFAULT 0 CONSTRAINT marketplace_cardtrader_selle_last_export_product_count_not_null NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_checkout_holds; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_checkout_holds (
    order_id text NOT NULL,
    listing_id uuid NOT NULL,
    quantity integer NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT marketplace_checkout_holds_quantity_check CHECK ((quantity > 0))
);


--
-- Name: marketplace_cm_expansion_rules; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_cm_expansion_rules (
    expansion_name text NOT NULL,
    cardmarket_locale text DEFAULT 'en'::text NOT NULL,
    cardtrader_expansion_code text DEFAULT ''::text CONSTRAINT marketplace_cm_expansion_rul_cardtrader_expansion_code_not_null NOT NULL,
    cardmarket_expansion_slug text CONSTRAINT marketplace_cm_expansion_rul_cardmarket_expansion_slug_not_null NOT NULL,
    cardmarket_set_code text DEFAULT ''::text NOT NULL,
    cardmarket_context_code text DEFAULT ''::text NOT NULL,
    number_format_rule text DEFAULT 'unknown'::text NOT NULL,
    applies_to_card_type text DEFAULT ''::text NOT NULL,
    confidence text DEFAULT 'candidate'::text NOT NULL,
    source text DEFAULT ''::text NOT NULL,
    notes text DEFAULT ''::text NOT NULL,
    verified_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT marketplace_cm_expansion_rules_confidence_check CHECK ((confidence = ANY (ARRAY['candidate'::text, 'verified'::text, 'manual'::text, 'rejected'::text]))),
    CONSTRAINT marketplace_cm_expansion_rules_number_format_rule_check CHECK ((number_format_rule = ANY (ARRAY['unknown'::text, 'name_only'::text, 'set_code_unpadded'::text, 'set_code_padded_2'::text, 'set_code_padded_3'::text, 'context_code'::text, 'manual'::text])))
);


--
-- Name: marketplace_cm_product_parsing; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_cm_product_parsing (
    blueprint_id bigint NOT NULL,
    cardmarket_locale text DEFAULT 'en'::text NOT NULL,
    card_name text DEFAULT ''::text NOT NULL,
    cardmarket_name text DEFAULT ''::text NOT NULL,
    expansion_name text DEFAULT ''::text NOT NULL,
    cardmarket_expansion_slug text DEFAULT ''::text CONSTRAINT marketplace_cm_product_parsi_cardmarket_expansion_slug_not_null NOT NULL,
    collector_number text DEFAULT ''::text NOT NULL,
    normalized_collector_number text DEFAULT ''::text CONSTRAINT marketplace_cm_product_pars_normalized_collector_numbe_not_null NOT NULL,
    cardmarket_set_code text DEFAULT ''::text NOT NULL,
    cardmarket_context_code text DEFAULT ''::text NOT NULL,
    cardmarket_variant_marker text DEFAULT ''::text CONSTRAINT marketplace_cm_product_parsi_cardmarket_variant_marker_not_null NOT NULL,
    cardmarket_product_slug text NOT NULL,
    cardmarket_url text NOT NULL,
    match_status text DEFAULT 'candidate'::text NOT NULL,
    confidence text DEFAULT 'candidate'::text NOT NULL,
    verification_method text DEFAULT ''::text NOT NULL,
    verification_source text DEFAULT ''::text NOT NULL,
    notes text DEFAULT ''::text NOT NULL,
    verified_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT marketplace_cm_product_parsing_confidence_check CHECK ((confidence = ANY (ARRAY['candidate'::text, 'verified'::text, 'manual'::text, 'rejected'::text]))),
    CONSTRAINT marketplace_cm_product_parsing_match_status_check CHECK ((match_status = ANY (ARRAY['candidate'::text, 'verified'::text, 'manual'::text, 'rejected'::text])))
);


--
-- Name: marketplace_cm_refinement_log; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_cm_refinement_log (
    id bigint NOT NULL,
    blueprint_id bigint NOT NULL,
    cardmarket_locale text DEFAULT 'en'::text NOT NULL,
    pasted_cardmarket_url text NOT NULL,
    candidate_cardmarket_url text DEFAULT ''::text NOT NULL,
    card_name text DEFAULT ''::text NOT NULL,
    expansion_name text DEFAULT ''::text NOT NULL,
    collector_number text DEFAULT ''::text NOT NULL,
    cardmarket_ids text[] DEFAULT '{}'::text[] NOT NULL,
    status text DEFAULT 'pending'::text NOT NULL,
    debug_uid text DEFAULT ''::text NOT NULL,
    debug_email text DEFAULT ''::text NOT NULL,
    debug_username text DEFAULT ''::text NOT NULL,
    notes text DEFAULT ''::text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    implemented_at timestamp with time zone,
    CONSTRAINT marketplace_cm_refinement_log_status_check CHECK ((status = ANY (ARRAY['pending'::text, 'implemented'::text, 'rejected'::text])))
);


--
-- Name: marketplace_cm_refinement_log_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.marketplace_cm_refinement_log_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: marketplace_cm_refinement_log_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.marketplace_cm_refinement_log_id_seq OWNED BY public.marketplace_cm_refinement_log.id;


--
-- Name: marketplace_cm_scrape_observations; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_cm_scrape_observations (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    cardmarket_url text NOT NULL,
    cardmarket_locale text DEFAULT 'en'::text NOT NULL,
    cardmarket_expansion_slug text DEFAULT ''::text CONSTRAINT marketplace_cm_scrape_observ_cardmarket_expansion_slug_not_null NOT NULL,
    cardmarket_product_slug text DEFAULT ''::text CONSTRAINT marketplace_cm_scrape_observat_cardmarket_product_slug_not_null NOT NULL,
    page_title text DEFAULT ''::text NOT NULL,
    scraped_name text DEFAULT ''::text NOT NULL,
    scraped_expansion text DEFAULT ''::text NOT NULL,
    collector_number text DEFAULT ''::text NOT NULL,
    collector_prefix text DEFAULT ''::text NOT NULL,
    numeric_collector_number text DEFAULT ''::text CONSTRAINT marketplace_cm_scrape_observa_numeric_collector_number_not_null NOT NULL,
    raw_title text DEFAULT ''::text NOT NULL,
    structured_payload jsonb DEFAULT '{}'::jsonb NOT NULL,
    page_context jsonb DEFAULT '{}'::jsonb NOT NULL,
    matched_blueprint_id bigint,
    match_confidence numeric,
    match_payload jsonb DEFAULT '{}'::jsonb NOT NULL,
    source text DEFAULT 'pokemon-card-extension'::text NOT NULL,
    extension_version text DEFAULT ''::text NOT NULL,
    user_agent text DEFAULT ''::text NOT NULL,
    debug_uid text DEFAULT ''::text NOT NULL,
    debug_email text DEFAULT ''::text NOT NULL,
    status text DEFAULT 'observed'::text NOT NULL,
    notes text DEFAULT ''::text NOT NULL,
    observed_at timestamp with time zone DEFAULT now() NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT marketplace_cm_scrape_observations_status_check CHECK ((status = ANY (ARRAY['observed'::text, 'matched'::text, 'verified'::text, 'rejected'::text])))
);


--
-- Name: marketplace_cm_verified_links; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_cm_verified_links (
    blueprint_id bigint NOT NULL,
    cardmarket_locale text DEFAULT 'en'::text NOT NULL,
    cardmarket_url text NOT NULL,
    cardmarket_product_slug text DEFAULT ''::text NOT NULL,
    card_name text DEFAULT ''::text NOT NULL,
    expansion_name text DEFAULT ''::text NOT NULL,
    collector_number text DEFAULT ''::text NOT NULL,
    source text DEFAULT ''::text NOT NULL,
    confidence text DEFAULT 'verified'::text NOT NULL,
    notes text DEFAULT ''::text NOT NULL,
    verified_at timestamp with time zone DEFAULT now() NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT marketplace_cm_verified_links_confidence_check CHECK ((confidence = ANY (ARRAY['verified'::text, 'manual'::text])))
);


--
-- Name: marketplace_expansion_aliases; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_expansion_aliases (
    alias text NOT NULL,
    normalized_alias text NOT NULL,
    compact_alias text NOT NULL,
    expansion_name text NOT NULL,
    normalized_expansion_name text CONSTRAINT marketplace_expansion_aliase_normalized_expansion_name_not_null NOT NULL,
    source text DEFAULT 'manual'::text NOT NULL,
    priority integer DEFAULT 100 NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_expansion_numbers; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_expansion_numbers (
    card_number text NOT NULL,
    number_int integer,
    normalized_number text NOT NULL,
    compact_number text NOT NULL,
    number_tokens text[] DEFAULT '{}'::text[] NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_hot_blueprints; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_hot_blueprints (
    blueprint_id bigint NOT NULL,
    name text NOT NULL,
    set_name text DEFAULT 'Pokemon'::text NOT NULL,
    card_number text DEFAULT ''::text NOT NULL,
    rarity text DEFAULT 'Card'::text NOT NULL,
    card_type text DEFAULT 'Card'::text NOT NULL,
    item_kind text DEFAULT 'single'::text NOT NULL,
    product_type text DEFAULT 'card'::text NOT NULL,
    views_1h integer DEFAULT 0 NOT NULL,
    searches_1h integer DEFAULT 0 NOT NULL,
    clicks_1h integer DEFAULT 0 NOT NULL,
    cart_adds_1h integer DEFAULT 0 NOT NULL,
    reserves_1h integer DEFAULT 0 NOT NULL,
    sales_1h integer DEFAULT 0 NOT NULL,
    hot_score_1h numeric DEFAULT 0 NOT NULL,
    views_24h integer DEFAULT 0 NOT NULL,
    searches_24h integer DEFAULT 0 NOT NULL,
    clicks_24h integer DEFAULT 0 NOT NULL,
    cart_adds_24h integer DEFAULT 0 NOT NULL,
    reserves_24h integer DEFAULT 0 NOT NULL,
    sales_24h integer DEFAULT 0 NOT NULL,
    hot_score_24h numeric DEFAULT 0 NOT NULL,
    views_7d integer DEFAULT 0 NOT NULL,
    searches_7d integer DEFAULT 0 NOT NULL,
    clicks_7d integer DEFAULT 0 NOT NULL,
    cart_adds_7d integer DEFAULT 0 NOT NULL,
    reserves_7d integer DEFAULT 0 NOT NULL,
    sales_7d integer DEFAULT 0 NOT NULL,
    hot_score_7d numeric DEFAULT 0 NOT NULL,
    last_event_at timestamp with time zone,
    metadata jsonb DEFAULT '{}'::jsonb NOT NULL,
    refreshed_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_leftover_art_layouts; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_leftover_art_layouts (
    ct_id bigint NOT NULL,
    layout text NOT NULL,
    source text DEFAULT ''::text NOT NULL,
    version text DEFAULT ''::text NOT NULL,
    sampled_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT marketplace_leftover_art_layouts_layout CHECK ((layout = ANY (ARRAY['window'::text, 'bleed'::text, 'landscape'::text, 'halfart'::text])))
);


--
-- Name: marketplace_leftover_art_shades; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_leftover_art_shades (
    ct_id bigint NOT NULL,
    shade text NOT NULL,
    sampled_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT marketplace_leftover_art_shades_hex CHECK ((shade ~ '^#[0-9a-f]{6}$'::text))
);


--
-- Name: marketplace_leftover_lang_scans; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_leftover_lang_scans (
    ct_id bigint NOT NULL,
    language text NOT NULL,
    scan_path text NOT NULL,
    source text DEFAULT 'tcgdex'::text NOT NULL,
    loaded_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT marketplace_leftover_lang_scans_language CHECK ((language = ANY (ARRAY['it'::text, 'fr'::text, 'de'::text, 'es'::text, 'pt'::text]))),
    CONSTRAINT marketplace_leftover_lang_scans_path CHECK ((scan_path ~ '^[A-Za-z0-9.-]+/[A-Za-z0-9.-]+/[A-Za-z0-9.-]+$'::text))
);


--
-- Name: marketplace_list_snapshots; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_list_snapshots (
    kind text NOT NULL,
    key text NOT NULL,
    body text NOT NULL,
    c1 bytea NOT NULL,
    card_count integer DEFAULT 0 NOT NULL,
    version text NOT NULL,
    built_at timestamp with time zone DEFAULT now() NOT NULL,
    c1v2 bytea,
    br_json bytea,
    br_c1 bytea,
    br_c1v2 bytea,
    dcb_c1v2 bytea,
    dcb_dict text
);


--
-- Name: marketplace_listing_revision_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.marketplace_listing_revision_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: marketplace_listing_stats_daily; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_listing_stats_daily (
    card_id text NOT NULL,
    observed_day date NOT NULL,
    source text NOT NULL,
    listed_count integer DEFAULT 0 NOT NULL,
    listed_quantity integer DEFAULT 0 NOT NULL,
    new_listings integer DEFAULT 0 NOT NULL,
    new_quantity integer DEFAULT 0 NOT NULL,
    sold_listings integer DEFAULT 0 NOT NULL,
    sold_quantity integer DEFAULT 0 NOT NULL,
    seller_count integer DEFAULT 0 NOT NULL,
    refreshed_at timestamp with time zone DEFAULT now() NOT NULL,
    sold_value_eur numeric DEFAULT 0 NOT NULL,
    median_sold_eur numeric
);


--
-- Name: marketplace_name_ngrams; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_name_ngrams (
    card_id bigint NOT NULL,
    name text NOT NULL,
    language text DEFAULT 'en'::text NOT NULL,
    source text DEFAULT 'canonical_name'::text NOT NULL,
    chunk text NOT NULL,
    chunk_length smallint NOT NULL,
    chunk_position smallint NOT NULL,
    is_prefix boolean DEFAULT false NOT NULL,
    source_weight real DEFAULT 1 NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT marketplace_name_ngrams_chunk_length_check CHECK (((chunk_length >= 2) AND (chunk_length <= 4)))
);


--
-- Name: marketplace_outbox; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_outbox (
    id bigint NOT NULL,
    event_type text NOT NULL,
    aggregate_id text NOT NULL,
    payload jsonb DEFAULT '{}'::jsonb NOT NULL,
    idempotency_key text,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    available_at timestamp with time zone DEFAULT now() NOT NULL,
    processed_at timestamp with time zone,
    attempts integer DEFAULT 0 NOT NULL,
    last_error text
);


--
-- Name: marketplace_outbox_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.marketplace_outbox_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: marketplace_outbox_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.marketplace_outbox_id_seq OWNED BY public.marketplace_outbox.id;


--
-- Name: marketplace_page_snapshots; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_page_snapshots (
    kind text NOT NULL,
    key text NOT NULL,
    head text NOT NULL,
    rows text[] NOT NULL,
    c1 bytea,
    version text NOT NULL,
    built_at timestamp with time zone DEFAULT now() NOT NULL,
    checked_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_price_observations; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_price_observations (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    blueprint_id bigint NOT NULL,
    source text DEFAULT 'pokoin_user_listing'::text NOT NULL,
    source_item_id text DEFAULT ''::text NOT NULL,
    observed_at timestamp with time zone DEFAULT now() NOT NULL,
    currency text DEFAULT 'PKN'::text NOT NULL,
    price numeric NOT NULL,
    price_pkn numeric NOT NULL,
    quantity integer DEFAULT 1 NOT NULL,
    condition text DEFAULT 'NM'::text NOT NULL,
    language text DEFAULT 'EN'::text NOT NULL,
    reverse boolean DEFAULT false NOT NULL,
    first_edition boolean DEFAULT false NOT NULL,
    foil_state text DEFAULT 'standard'::text NOT NULL,
    variant_state text DEFAULT ''::text NOT NULL,
    sealed boolean DEFAULT false NOT NULL,
    signed boolean DEFAULT false NOT NULL,
    graded boolean DEFAULT false NOT NULL,
    grading_company text,
    grade text,
    metadata jsonb DEFAULT '{}'::jsonb NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT marketplace_price_observations_price_check CHECK ((price > (0)::numeric)),
    CONSTRAINT marketplace_price_observations_price_pkn_check CHECK ((price_pkn > (0)::numeric)),
    CONSTRAINT marketplace_price_observations_quantity_check CHECK ((quantity >= 0))
);


--
-- Name: marketplace_query_chunk_events; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_query_chunk_events (
    language text DEFAULT 'en'::text NOT NULL,
    chunk text NOT NULL,
    next_chunk text DEFAULT ''::text NOT NULL,
    event_type text DEFAULT 'search'::text NOT NULL,
    event_count bigint DEFAULT 0 NOT NULL,
    total_weight bigint DEFAULT 0 NOT NULL,
    first_seen_at timestamp with time zone DEFAULT now() NOT NULL,
    last_seen_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_rails; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_rails (
    id text NOT NULL,
    cards jsonb DEFAULT '[]'::jsonb NOT NULL,
    meta jsonb DEFAULT '{}'::jsonb NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_rarities; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_rarities (
    rarity text NOT NULL,
    normalized_rarity text NOT NULL,
    compact_rarity text NOT NULL,
    rarity_tokens text[] DEFAULT '{}'::text[] NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_rate_limits; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_rate_limits (
    bucket text NOT NULL,
    window_start bigint NOT NULL,
    hits bigint DEFAULT 1 NOT NULL
);


--
-- Name: marketplace_safe_items; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_safe_items (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    owner_uid text NOT NULL,
    card_id text NOT NULL,
    blueprint_id text DEFAULT ''::text NOT NULL,
    marketplace_game text DEFAULT 'pokemon'::text NOT NULL,
    card_name text DEFAULT ''::text NOT NULL,
    set_name text DEFAULT ''::text NOT NULL,
    collector_number text DEFAULT ''::text NOT NULL,
    card_image_url text DEFAULT ''::text NOT NULL,
    condition text DEFAULT 'NM'::text NOT NULL,
    language text DEFAULT 'EN'::text NOT NULL,
    foil_state text DEFAULT 'standard'::text NOT NULL,
    reverse boolean DEFAULT false NOT NULL,
    first_edition boolean DEFAULT false NOT NULL,
    signed boolean DEFAULT false NOT NULL,
    altered boolean DEFAULT false NOT NULL,
    graded boolean DEFAULT false NOT NULL,
    grading_company text,
    grade text,
    certification_id text,
    quantity integer DEFAULT 1 NOT NULL,
    trade_value_pkn numeric,
    notes text DEFAULT ''::text NOT NULL,
    source text DEFAULT 'manual'::text NOT NULL,
    source_scan_batch_id uuid,
    source_scan_item_id uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT marketplace_safe_items_quantity_check CHECK ((quantity > 0)),
    CONSTRAINT marketplace_safe_items_trade_value_pkn_check CHECK (((trade_value_pkn IS NULL) OR (trade_value_pkn >= (0)::numeric)))
);


--
-- Name: marketplace_search_candidates; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_search_candidates (
    card_id bigint NOT NULL,
    name text NOT NULL,
    source_name text DEFAULT ''::text NOT NULL,
    display_name text DEFAULT ''::text NOT NULL,
    canonical_name text DEFAULT ''::text NOT NULL,
    set_name text DEFAULT 'Pokemon'::text NOT NULL,
    card_number text DEFAULT ''::text NOT NULL,
    product_variant text DEFAULT ''::text NOT NULL,
    rarity text DEFAULT 'Card'::text NOT NULL,
    card_type text DEFAULT 'Card'::text NOT NULL,
    item_kind text DEFAULT 'single'::text NOT NULL,
    product_type text DEFAULT 'card'::text NOT NULL,
    trainer_name text DEFAULT ''::text NOT NULL,
    image_url text,
    cdn_image_url text,
    preview_image_url text,
    homepage_image_url text,
    card_palette jsonb DEFAULT '{}'::jsonb NOT NULL,
    emoji text DEFAULT ''::text NOT NULL,
    search_text text DEFAULT ''::text NOT NULL,
    name_prefix text DEFAULT ''::text NOT NULL,
    set_prefix text DEFAULT ''::text NOT NULL,
    expansion_name text DEFAULT ''::text NOT NULL,
    search_weight numeric DEFAULT 0 NOT NULL,
    imported_at timestamp with time zone,
    projected_at timestamp with time zone DEFAULT now() NOT NULL,
    ct_id bigint NOT NULL,
    version text,
    art_layout text DEFAULT ''::text NOT NULL,
    artist text DEFAULT ''::text NOT NULL,
    illustrator text DEFAULT ''::text NOT NULL,
    pokedex_num integer DEFAULT 10000 NOT NULL,
    expansion_sort integer DEFAULT 0 NOT NULL,
    collector_sort integer DEFAULT 0 NOT NULL,
    artwork_cluster_sort integer DEFAULT 0 NOT NULL,
    pokedex_sort bigint DEFAULT 0 NOT NULL,
    rarity_kind text DEFAULT ''::text NOT NULL,
    set_order integer DEFAULT 0 NOT NULL,
    CONSTRAINT marketplace_search_candidates_item_kind_check CHECK ((item_kind = ANY (ARRAY['single'::text, 'product'::text]))),
    CONSTRAINT marketplace_search_candidates_rarity_kind_check CHECK ((rarity_kind = ANY (ARRAY[''::text, 'rainbow'::text, 'gold'::text, 'ghost'::text])))
);


--
-- Name: marketplace_seller_books; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_seller_books (
    seller_uid text NOT NULL,
    game text NOT NULL,
    stamp text NOT NULL,
    profile text DEFAULT ''::text NOT NULL,
    seller jsonb NOT NULL,
    body bytea NOT NULL,
    listings integer DEFAULT 0 NOT NULL,
    built_at timestamp with time zone DEFAULT now() NOT NULL,
    requested_at timestamp with time zone DEFAULT now() NOT NULL,
    username text,
    version text,
    br bytea
);


--
-- Name: marketplace_set_card_counts; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_set_card_counts (
    set_name text NOT NULL,
    slug text DEFAULT ''::text NOT NULL,
    catalog_card_count integer DEFAULT 0 NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_trainers; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_trainers (
    trainer_name text NOT NULL,
    aliases text[] DEFAULT '{}'::text[] NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_user_carts; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_user_carts (
    user_uid text NOT NULL,
    items jsonb DEFAULT '[]'::jsonb NOT NULL,
    saved jsonb DEFAULT '[]'::jsonb NOT NULL,
    gift boolean DEFAULT false NOT NULL,
    card_ids bigint[] DEFAULT '{}'::bigint[] NOT NULL,
    rev bigint DEFAULT 0 NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_user_listing_events; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_user_listing_events (
    id bigint NOT NULL,
    listing_id uuid,
    card_id text NOT NULL,
    seller_uid text DEFAULT ''::text NOT NULL,
    event_type text NOT NULL,
    quantity_before integer,
    quantity_after integer,
    status_before text,
    status_after text,
    price_pkn numeric,
    occurred_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_user_listing_events_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.marketplace_user_listing_events_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: marketplace_user_listing_events_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.marketplace_user_listing_events_id_seq OWNED BY public.marketplace_user_listing_events.id;


--
-- Name: marketplace_user_listings; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_user_listings (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    card_id text NOT NULL,
    seller_uid text NOT NULL,
    seller_name text DEFAULT 'Pokoin seller'::text NOT NULL,
    seller_country text DEFAULT 'EU'::text NOT NULL,
    seller_reputation_label text DEFAULT 'New'::text NOT NULL,
    condition text DEFAULT 'NM'::text NOT NULL,
    language text DEFAULT 'EN'::text NOT NULL,
    price_pkn numeric NOT NULL,
    quantity_available integer DEFAULT 1 NOT NULL,
    signed boolean DEFAULT false NOT NULL,
    reverse boolean DEFAULT false NOT NULL,
    first_edition boolean DEFAULT false NOT NULL,
    foil_state text DEFAULT 'standard'::text NOT NULL,
    variant_state text DEFAULT ''::text NOT NULL,
    sealed boolean DEFAULT false NOT NULL,
    graded boolean DEFAULT false NOT NULL,
    grading_company text,
    grade text,
    certification_id text,
    shipping_available boolean DEFAULT true NOT NULL,
    reserve_available boolean DEFAULT false NOT NULL,
    nft_available boolean DEFAULT false NOT NULL,
    seller_comment text DEFAULT ''::text NOT NULL,
    source text DEFAULT 'pokoin_user_listing'::text NOT NULL,
    source_listing_id text DEFAULT ''::text NOT NULL,
    status text DEFAULT 'active'::text NOT NULL,
    card_name text DEFAULT ''::text NOT NULL,
    card_image_url text DEFAULT ''::text NOT NULL,
    set_name text DEFAULT ''::text NOT NULL,
    collector_number text DEFAULT ''::text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    location text DEFAULT ''::text NOT NULL,
    altered boolean DEFAULT false NOT NULL,
    photo_urls text[] DEFAULT '{}'::text[] NOT NULL,
    marketplace_game text DEFAULT 'pokemon'::text NOT NULL,
    revision bigint DEFAULT nextval('public.marketplace_listing_revision_seq'::regclass) NOT NULL,
    CONSTRAINT marketplace_user_listings_price_pkn_check CHECK (((price_pkn >= (0)::numeric) AND ((price_pkn > (0)::numeric) OR (status <> 'active'::text)))),
    CONSTRAINT marketplace_user_listings_quantity_available_check CHECK (((quantity_available >= 0) AND (quantity_available <= 999999))),
    CONSTRAINT marketplace_user_listings_status_check CHECK ((status = ANY (ARRAY['active'::text, 'paused'::text, 'inactive'::text, 'sold_out'::text])))
);


--
-- Name: marketplace_user_recents; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_user_recents (
    user_uid text NOT NULL,
    card_ids bigint[] DEFAULT '{}'::bigint[] NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    game text DEFAULT 'pokemon'::text NOT NULL
);


--
-- Name: marketplace_ux_events; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_ux_events (
    id bigint NOT NULL,
    occurred_at timestamp with time zone DEFAULT now() NOT NULL,
    event_type text NOT NULL,
    session_id text,
    visitor_id text,
    signed_in boolean DEFAULT false NOT NULL,
    path text,
    card_id bigint,
    metadata jsonb DEFAULT '{}'::jsonb NOT NULL,
    CONSTRAINT marketplace_ux_events_event_type_present CHECK ((event_type <> ''::text))
);


--
-- Name: marketplace_ux_events_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.marketplace_ux_events_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: marketplace_ux_events_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.marketplace_ux_events_id_seq OWNED BY public.marketplace_ux_events.id;


--
-- Name: marketplace_variations; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_variations (
    variation_key text NOT NULL,
    label text NOT NULL,
    aliases text[] DEFAULT '{}'::text[] NOT NULL,
    normalized_aliases text[] DEFAULT '{}'::text[] NOT NULL,
    compact_aliases text[] DEFAULT '{}'::text[] NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: marketplace_visual_kind; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.marketplace_visual_kind (
    ct_id bigint NOT NULL,
    item_kind text NOT NULL,
    product_type text NOT NULL,
    model text DEFAULT 'qwen3-vl:32b-instruct'::text NOT NULL,
    why text DEFAULT ''::text NOT NULL,
    image_key text DEFAULT ''::text NOT NULL,
    classified_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT marketplace_visual_kind_item_kind_check CHECK ((item_kind = ANY (ARRAY['single'::text, 'product'::text])))
);


--
-- Name: news_events; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.news_events (
    id bigint NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    event_type text NOT NULL,
    article_id text NOT NULL,
    article_path text NOT NULL,
    pv text NOT NULL,
    visitor text NOT NULL,
    source text,
    "position" smallint,
    depth smallint,
    seconds integer,
    CONSTRAINT news_events_event_type_check CHECK ((event_type = ANY (ARRAY['impression'::text, 'click'::text, 'view'::text, 'read'::text, 'leave'::text])))
);


--
-- Name: news_events_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.news_events_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: news_events_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.news_events_id_seq OWNED BY public.news_events.id;


--
-- Name: poko_discord_links; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.poko_discord_links (
    id bigint NOT NULL,
    firebase_uid text NOT NULL,
    discord_user_id text NOT NULL,
    discord_username text DEFAULT ''::text NOT NULL,
    discord_display_name text DEFAULT ''::text NOT NULL,
    linked_at timestamp with time zone DEFAULT now() NOT NULL,
    unlinked_at timestamp with time zone
);


--
-- Name: poko_discord_links_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.poko_discord_links_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: poko_discord_links_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.poko_discord_links_id_seq OWNED BY public.poko_discord_links.id;


--
-- Name: poko_telegram_link_codes; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.poko_telegram_link_codes (
    code_hash text NOT NULL,
    firebase_uid text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    redeemed_at timestamp with time zone
);


--
-- Name: poko_telegram_links; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.poko_telegram_links (
    id bigint NOT NULL,
    firebase_uid text NOT NULL,
    telegram_user_id text NOT NULL,
    telegram_username text DEFAULT ''::text NOT NULL,
    telegram_display_name text DEFAULT ''::text NOT NULL,
    linked_at timestamp with time zone DEFAULT now() NOT NULL,
    unlinked_at timestamp with time zone
);


--
-- Name: poko_telegram_links_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.poko_telegram_links_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: poko_telegram_links_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.poko_telegram_links_id_seq OWNED BY public.poko_telegram_links.id;


--
-- Name: poko_user_personal_snapshot; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.poko_user_personal_snapshot (
    firebase_uid text NOT NULL,
    watchlist_card_ids bigint[] DEFAULT '{}'::bigint[] NOT NULL,
    cart_items jsonb DEFAULT '[]'::jsonb NOT NULL,
    desk_card_id bigint,
    desk_card_name text,
    desk_set_name text,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: pokoin_card_version_groups; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.pokoin_card_version_groups (
    gameplay_name text NOT NULL,
    version_count integer DEFAULT 1 NOT NULL,
    leftover_printing_count integer DEFAULT 1 NOT NULL,
    reprint_cluster_id text,
    alt_cluster_count integer DEFAULT 0 NOT NULL,
    qwen_status text DEFAULT 'auto'::text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: pokoin_expansion_name_sort; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.pokoin_expansion_name_sort (
    expansion_name text NOT NULL,
    expansion_sort integer NOT NULL
);


--
-- Name: pokoin_pokedex_name_sort; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.pokoin_pokedex_name_sort (
    name text NOT NULL,
    pokedex_num integer NOT NULL
);


--
-- Name: pokoin_printing_cm_links; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.pokoin_printing_cm_links (
    public_id bigint NOT NULL,
    ct_id bigint,
    cm_url text NOT NULL,
    cm_product_id bigint,
    n_candidates integer DEFAULT 1,
    method text,
    all_urls jsonb,
    series text,
    source text DEFAULT 'candyext-cm-dump-2026-10-04'::text,
    created_at timestamp with time zone DEFAULT now()
);


--
-- Name: pokoin_version_sets; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.pokoin_version_sets (
    version text NOT NULL,
    gameplay_name text DEFAULT ''::text NOT NULL,
    member_count integer DEFAULT 1 NOT NULL,
    source text DEFAULT 'singleton'::text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    art_layout text DEFAULT ''::text NOT NULL,
    art_layout_source text DEFAULT ''::text NOT NULL
);


--
-- Name: rarity_languages; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.rarity_languages (
    rarity text NOT NULL,
    language text NOT NULL,
    localized_name text NOT NULL,
    source text DEFAULT ''::text NOT NULL,
    source_id text DEFAULT ''::text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT rarity_languages_language_check CHECK ((language = ANY (ARRAY['en'::text, 'it'::text, 'fr'::text, 'de'::text, 'es'::text, 'jp'::text, 'pt'::text, 'nl'::text, 'pl'::text, 'ru'::text, 'ko'::text, 'zh'::text, 'zht'::text, 'id'::text, 'th'::text, 'vi'::text]))),
    CONSTRAINT rarity_languages_localized_check CHECK ((localized_name <> ''::text)),
    CONSTRAINT rarity_languages_rarity_check CHECK ((rarity <> ''::text))
);


--
-- Name: scan_batches; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.scan_batches (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    seller_uid text NOT NULL,
    status text DEFAULT 'open'::text NOT NULL,
    title text DEFAULT ''::text NOT NULL,
    defaults jsonb DEFAULT '{}'::jsonb NOT NULL,
    defaults_version integer DEFAULT 1 NOT NULL,
    defaults_history jsonb DEFAULT '[]'::jsonb NOT NULL,
    item_seq bigint DEFAULT 0 NOT NULL,
    item_position integer DEFAULT 0 NOT NULL,
    submit_key text,
    submit_result jsonb,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    submitted_at timestamp with time zone,
    CONSTRAINT scan_batches_defaults_version_check CHECK ((defaults_version >= 1)),
    CONSTRAINT scan_batches_status_check CHECK ((status = ANY (ARRAY['open'::text, 'submitted'::text, 'discarded'::text])))
);


--
-- Name: scan_items; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.scan_items (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    batch_id uuid NOT NULL,
    seller_uid text NOT NULL,
    scan_event_id uuid,
    session_id uuid,
    client_sequence integer,
    captured_at timestamp with time zone,
    received_at timestamp with time zone DEFAULT now() NOT NULL,
    recognition_state text NOT NULL,
    recognition jsonb DEFAULT '{}'::jsonb NOT NULL,
    defaults_version integer,
    defaults_snapshot jsonb DEFAULT '{}'::jsonb NOT NULL,
    image bytea,
    timings jsonb DEFAULT '{}'::jsonb NOT NULL,
    seq bigint NOT NULL,
    "position" double precision NOT NULL,
    status text DEFAULT 'active'::text NOT NULL,
    merged_into uuid,
    reviewed boolean DEFAULT false NOT NULL,
    card_id text,
    card_name text DEFAULT ''::text NOT NULL,
    set_name text DEFAULT ''::text NOT NULL,
    collector_number text DEFAULT ''::text NOT NULL,
    image_url text DEFAULT ''::text NOT NULL,
    nationality text DEFAULT ''::text NOT NULL,
    condition text DEFAULT 'NM'::text NOT NULL,
    language text DEFAULT 'EN'::text NOT NULL,
    foil_state text DEFAULT 'standard'::text NOT NULL,
    first_edition boolean DEFAULT false NOT NULL,
    signed boolean DEFAULT false NOT NULL,
    altered boolean DEFAULT false NOT NULL,
    graded boolean DEFAULT false NOT NULL,
    grading_company text,
    grade text,
    certification_id text,
    location text DEFAULT ''::text NOT NULL,
    quantity integer DEFAULT 1 NOT NULL,
    price_pkn numeric,
    price_suggested boolean DEFAULT false NOT NULL,
    seller_comment text DEFAULT ''::text NOT NULL,
    listing_id uuid,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    pricing jsonb,
    photo_urls text[] DEFAULT '{}'::text[] NOT NULL,
    CONSTRAINT scan_items_image_check CHECK (((image IS NULL) OR (octet_length(image) <= 60000))),
    CONSTRAINT scan_items_price_pkn_check CHECK (((price_pkn IS NULL) OR (price_pkn > (0)::numeric))),
    CONSTRAINT scan_items_quantity_check CHECK (((quantity >= 1) AND (quantity <= 99))),
    CONSTRAINT scan_items_recognition_state_check CHECK ((recognition_state = ANY (ARRAY['matched'::text, 'ambiguous'::text, 'unmatched'::text, 'manual'::text]))),
    CONSTRAINT scan_items_status_check CHECK ((status = ANY (ARRAY['active'::text, 'removed'::text, 'merged'::text, 'submitted'::text])))
);


--
-- Name: scan_pairings; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.scan_pairings (
    pin character(4) NOT NULL,
    session_id uuid NOT NULL,
    qr_secret text NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT scan_pairings_pin_check CHECK ((pin ~ '^[0-9]{4}$'::text))
);


--
-- Name: scan_rate_limits; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.scan_rate_limits (
    bucket text NOT NULL,
    window_start timestamp with time zone NOT NULL,
    hits integer DEFAULT 0 NOT NULL
);


--
-- Name: scan_sessions; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.scan_sessions (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    seller_uid text NOT NULL,
    batch_id uuid NOT NULL,
    status text DEFAULT 'waiting'::text NOT NULL,
    end_reason text,
    paused boolean DEFAULT false NOT NULL,
    phone_token_hash text,
    phone_label text DEFAULT ''::text NOT NULL,
    phone_connected_at timestamp with time zone,
    phone_last_seen_at timestamp with time zone,
    phone_scans integer DEFAULT 0 NOT NULL,
    last_scan_at timestamp with time zone,
    last_activity_at timestamp with time zone DEFAULT now() NOT NULL,
    version bigint DEFAULT 1 NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    ended_at timestamp with time zone,
    CONSTRAINT scan_sessions_end_reason_check CHECK (((end_reason IS NULL) OR (end_reason = ANY (ARRAY['completed'::text, 'expired'::text, 'logout'::text, 'replaced'::text, 'discarded'::text])))),
    CONSTRAINT scan_sessions_status_check CHECK ((status = ANY (ARRAY['waiting'::text, 'connected'::text, 'ended'::text])))
);


--
-- Name: seller_api_events; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.seller_api_events (
    id bigint NOT NULL,
    seller_uid text NOT NULL,
    event_id text NOT NULL,
    cause text NOT NULL,
    body text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    transaction xid8 DEFAULT pg_current_xact_id() NOT NULL
);


--
-- Name: seller_api_events_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.seller_api_events_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: seller_api_events_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.seller_api_events_id_seq OWNED BY public.seller_api_events.id;


--
-- Name: seller_api_grants; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.seller_api_grants (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    seller_uid text NOT NULL,
    client text NOT NULL,
    label text DEFAULT ''::text NOT NULL,
    scope text NOT NULL,
    token_hash text NOT NULL,
    token_prefix text NOT NULL,
    shared_secret jsonb NOT NULL,
    webhook_url text DEFAULT ''::text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    last_used_at timestamp with time zone,
    revoked_at timestamp with time zone,
    batch_delivery boolean DEFAULT false NOT NULL,
    webhook_claimed_at timestamp with time zone,
    webhook_retry_at timestamp with time zone,
    webhook_failures smallint DEFAULT 0 NOT NULL
);


--
-- Name: seller_api_listing_keys; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.seller_api_listing_keys (
    grant_id uuid NOT NULL,
    idempotency_key text NOT NULL,
    listing_id uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    binding text DEFAULT 'created'::text NOT NULL,
    CONSTRAINT seller_api_listing_keys_binding_check CHECK ((binding = ANY (ARRAY['created'::text, 'matched'::text])))
);


--
-- Name: seller_channel_devices; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.seller_channel_devices (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    seller_uid text NOT NULL,
    channel text NOT NULL,
    grant_id uuid NOT NULL,
    label text DEFAULT ''::text NOT NULL,
    enabled boolean DEFAULT false NOT NULL,
    signed_in boolean DEFAULT false NOT NULL,
    running boolean DEFAULT false NOT NULL,
    worker_version text DEFAULT ''::text NOT NULL,
    last_heartbeat_at timestamp with time zone,
    last_error text,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    revoked_at timestamp with time zone
);


--
-- Name: seller_pricing_drop_alerts; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.seller_pricing_drop_alerts (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    seller_uid text NOT NULL,
    batch_id text NOT NULL,
    group_id text NOT NULL,
    group_name text DEFAULT ''::text NOT NULL,
    strategy_id text DEFAULT ''::text NOT NULL,
    strategy_name text DEFAULT ''::text NOT NULL,
    listing_id uuid NOT NULL,
    card_id text DEFAULT ''::text NOT NULL,
    marketplace_game text DEFAULT 'pokemon'::text NOT NULL,
    card_name text DEFAULT ''::text NOT NULL,
    set_name text DEFAULT ''::text NOT NULL,
    card_image_url text DEFAULT ''::text NOT NULL,
    condition text DEFAULT 'NM'::text NOT NULL,
    language text DEFAULT 'EN'::text NOT NULL,
    old_price_pkn numeric NOT NULL,
    new_price_pkn numeric NOT NULL,
    drop_pct numeric NOT NULL,
    insights jsonb DEFAULT '{}'::jsonb NOT NULL,
    status text DEFAULT 'pending'::text NOT NULL,
    notified_event_id text DEFAULT ''::text NOT NULL,
    notified_at timestamp with time zone,
    decided_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT seller_pricing_drop_alerts_status_check CHECK ((status = ANY (ARRAY['pending'::text, 'kept'::text, 'restored'::text])))
);


--
-- Name: seller_pricing_group_members; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.seller_pricing_group_members (
    listing_id uuid NOT NULL,
    group_id text NOT NULL,
    seller_uid text NOT NULL,
    added_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: seller_pricing_groups; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.seller_pricing_groups (
    id text NOT NULL,
    seller_uid text NOT NULL,
    name text NOT NULL,
    strategy_id text NOT NULL,
    auto_daily boolean DEFAULT false NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    last_applied_at timestamp with time zone,
    last_applied jsonb
);


--
-- Name: seller_webhook_deliveries; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.seller_webhook_deliveries (
    id bigint NOT NULL,
    grant_id uuid NOT NULL,
    event_pk bigint NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    available_at timestamp with time zone DEFAULT now() NOT NULL,
    delivered_at timestamp with time zone,
    attempts integer DEFAULT 0 NOT NULL,
    last_status integer,
    last_error text,
    rank smallint DEFAULT 0 NOT NULL,
    delivered_via text DEFAULT 'push'::text NOT NULL,
    CONSTRAINT seller_webhook_deliveries_delivered_via_check CHECK ((delivered_via = ANY (ARRAY['push'::text, 'read'::text])))
);


--
-- Name: seller_webhook_deliveries_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.seller_webhook_deliveries_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: seller_webhook_deliveries_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.seller_webhook_deliveries_id_seq OWNED BY public.seller_webhook_deliveries.id;


--
-- Name: tcgnotify_price_guide; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.tcgnotify_price_guide (
    game text NOT NULL,
    id_product bigint NOT NULL,
    day date NOT NULL,
    min_price numeric,
    loaded_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: tcgnotify_price_guide_runs; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.tcgnotify_price_guide_runs (
    game text NOT NULL,
    day date NOT NULL,
    products integer NOT NULL,
    changed integer NOT NULL,
    loaded_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: snapshots id; Type: DEFAULT; Schema: cm_prices; Owner: -
--

ALTER TABLE ONLY cm_prices.snapshots ALTER COLUMN id SET DEFAULT nextval('cm_prices.snapshots_id_seq'::regclass);


--
-- Name: cardtrader_zero_picks id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.cardtrader_zero_picks ALTER COLUMN id SET DEFAULT nextval('public.cardtrader_zero_picks_id_seq'::regclass);


--
-- Name: channel_sync_jobs id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.channel_sync_jobs ALTER COLUMN id SET DEFAULT nextval('public.channel_sync_jobs_id_seq'::regclass);


--
-- Name: flutter_debug_logs id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.flutter_debug_logs ALTER COLUMN id SET DEFAULT nextval('public.flutter_debug_logs_id_seq'::regclass);


--
-- Name: marketplace_ambassador_contributions id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_ambassador_contributions ALTER COLUMN id SET DEFAULT nextval('public.marketplace_ambassador_contributions_id_seq'::regclass);


--
-- Name: marketplace_artist_debug_skips id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_artist_debug_skips ALTER COLUMN id SET DEFAULT nextval('public.marketplace_artist_debug_skips_id_seq'::regclass);


--
-- Name: marketplace_card_events id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_events ALTER COLUMN id SET DEFAULT nextval('public.marketplace_card_events_id_seq'::regclass);


--
-- Name: marketplace_cm_refinement_log id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_cm_refinement_log ALTER COLUMN id SET DEFAULT nextval('public.marketplace_cm_refinement_log_id_seq'::regclass);


--
-- Name: marketplace_outbox id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_outbox ALTER COLUMN id SET DEFAULT nextval('public.marketplace_outbox_id_seq'::regclass);


--
-- Name: marketplace_user_listing_events id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_user_listing_events ALTER COLUMN id SET DEFAULT nextval('public.marketplace_user_listing_events_id_seq'::regclass);


--
-- Name: marketplace_ux_events id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_ux_events ALTER COLUMN id SET DEFAULT nextval('public.marketplace_ux_events_id_seq'::regclass);


--
-- Name: news_events id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.news_events ALTER COLUMN id SET DEFAULT nextval('public.news_events_id_seq'::regclass);


--
-- Name: poko_discord_links id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.poko_discord_links ALTER COLUMN id SET DEFAULT nextval('public.poko_discord_links_id_seq'::regclass);


--
-- Name: poko_telegram_links id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.poko_telegram_links ALTER COLUMN id SET DEFAULT nextval('public.poko_telegram_links_id_seq'::regclass);


--
-- Name: seller_api_events id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.seller_api_events ALTER COLUMN id SET DEFAULT nextval('public.seller_api_events_id_seq'::regclass);


--
-- Name: seller_webhook_deliveries id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.seller_webhook_deliveries ALTER COLUMN id SET DEFAULT nextval('public.seller_webhook_deliveries_id_seq'::regclass);


--
-- Name: breaker breaker_pkey; Type: CONSTRAINT; Schema: cm_prices; Owner: -
--

ALTER TABLE ONLY cm_prices.breaker
    ADD CONSTRAINT breaker_pkey PRIMARY KEY (id);


--
-- Name: current current_pkey; Type: CONSTRAINT; Schema: cm_prices; Owner: -
--

ALTER TABLE ONLY cm_prices.current
    ADD CONSTRAINT current_pkey PRIMARY KEY (singleton);


--
-- Name: snapshots snapshots_pkey; Type: CONSTRAINT; Schema: cm_prices; Owner: -
--

ALTER TABLE ONLY cm_prices.snapshots
    ADD CONSTRAINT snapshots_pkey PRIMARY KEY (id);


--
-- Name: assistant_user_current_pages assistant_user_current_pages_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.assistant_user_current_pages
    ADD CONSTRAINT assistant_user_current_pages_pkey PRIMARY KEY (session_id, user_uid);


--
-- Name: card_name_languages card_name_languages_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.card_name_languages
    ADD CONSTRAINT card_name_languages_pkey PRIMARY KEY (name, language);


--
-- Name: cardmarket_offer_daily cardmarket_offer_daily_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.cardmarket_offer_daily
    ADD CONSTRAINT cardmarket_offer_daily_pkey PRIMARY KEY (cm_product_id, day, language, condition, seller_type, finish, first_edition);


--
-- Name: cardmarket_offer_minimums cardmarket_offer_minimums_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.cardmarket_offer_minimums
    ADD CONSTRAINT cardmarket_offer_minimums_pkey PRIMARY KEY (cm_product_id, language, condition, finish, first_edition, seller_type);


--
-- Name: cardmarket_price_guide cardmarket_price_guide_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.cardmarket_price_guide
    ADD CONSTRAINT cardmarket_price_guide_pkey PRIMARY KEY (game, id_product, day);


--
-- Name: cardmarket_price_guide_runs cardmarket_price_guide_runs_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.cardmarket_price_guide_runs
    ADD CONSTRAINT cardmarket_price_guide_runs_pkey PRIMARY KEY (game, day);


--
-- Name: cardrails_auth_codes cardrails_auth_codes_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.cardrails_auth_codes
    ADD CONSTRAINT cardrails_auth_codes_pkey PRIMARY KEY (code_hash);


--
-- Name: cardtrader_blueprint_daily_analytics cardtrader_blueprint_daily_analytics_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.cardtrader_blueprint_daily_analytics
    ADD CONSTRAINT cardtrader_blueprint_daily_analytics_pkey PRIMARY KEY (observed_day, blueprint_id);


--
-- Name: cardtrader_blueprint_listing_cache cardtrader_blueprint_listing_cache_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.cardtrader_blueprint_listing_cache
    ADD CONSTRAINT cardtrader_blueprint_listing_cache_pkey PRIMARY KEY (blueprint_id);


--
-- Name: cardtrader_blueprint_population_daily cardtrader_blueprint_population_daily_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.cardtrader_blueprint_population_daily
    ADD CONSTRAINT cardtrader_blueprint_population_daily_pkey PRIMARY KEY (observed_day, blueprint_id);


--
-- Name: cardtrader_facet_price_runs cardtrader_facet_price_runs_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.cardtrader_facet_price_runs
    ADD CONSTRAINT cardtrader_facet_price_runs_pkey PRIMARY KEY (game);


--
-- Name: cardtrader_facet_prices cardtrader_facet_prices_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.cardtrader_facet_prices
    ADD CONSTRAINT cardtrader_facet_prices_pkey PRIMARY KEY (game, card_id, language, condition, foil, first_edition);


--
-- Name: cardtrader_market_listing_removed_history cardtrader_market_listing_removed_history_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.cardtrader_market_listing_removed_history
    ADD CONSTRAINT cardtrader_market_listing_removed_history_pkey PRIMARY KEY (id);


--
-- Name: cardtrader_market_listing_snapshots cardtrader_market_listing_snapshots_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.cardtrader_market_listing_snapshots
    ADD CONSTRAINT cardtrader_market_listing_snapshots_pkey PRIMARY KEY (provider, external_listing_id);


--
-- Name: cardtrader_seller_stock_daily cardtrader_seller_stock_daily_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.cardtrader_seller_stock_daily
    ADD CONSTRAINT cardtrader_seller_stock_daily_pkey PRIMARY KEY (snapshot_date, seller_id, game_id);


--
-- Name: cardtrader_seller_vacation cardtrader_seller_vacation_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.cardtrader_seller_vacation
    ADD CONSTRAINT cardtrader_seller_vacation_pkey PRIMARY KEY (provider, seller_account_id);


--
-- Name: cardtrader_sold_daily_owner cardtrader_sold_daily_owner_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.cardtrader_sold_daily_owner
    ADD CONSTRAINT cardtrader_sold_daily_owner_pkey PRIMARY KEY (observed_day);


--
-- Name: cardtrader_sold_daily cardtrader_sold_daily_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.cardtrader_sold_daily
    ADD CONSTRAINT cardtrader_sold_daily_pkey PRIMARY KEY (blueprint_id, observed_day, condition, language, reverse, first_edition, graded);


--
-- Name: cardtrader_sync_decisions cardtrader_sync_decisions_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.cardtrader_sync_decisions
    ADD CONSTRAINT cardtrader_sync_decisions_pkey PRIMARY KEY (seller_uid, ct_product_id);


--
-- Name: cardtrader_zero_picks cardtrader_zero_picks_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.cardtrader_zero_picks
    ADD CONSTRAINT cardtrader_zero_picks_pkey PRIMARY KEY (id);


--
-- Name: channel_listing_links channel_listing_links_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.channel_listing_links
    ADD CONSTRAINT channel_listing_links_pkey PRIMARY KEY (channel, listing_id);


--
-- Name: channel_order_stock_applied channel_order_stock_applied_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.channel_order_stock_applied
    ADD CONSTRAINT channel_order_stock_applied_pkey PRIMARY KEY (channel, seller_uid, external_order_id, line_key);


--
-- Name: channel_orders channel_orders_channel_seller_uid_external_order_id_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.channel_orders
    ADD CONSTRAINT channel_orders_channel_seller_uid_external_order_id_key UNIQUE (channel, seller_uid, external_order_id);


--
-- Name: channel_orders channel_orders_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.channel_orders
    ADD CONSTRAINT channel_orders_pkey PRIMARY KEY (id);


--
-- Name: channel_price_rules channel_price_rules_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.channel_price_rules
    ADD CONSTRAINT channel_price_rules_pkey PRIMARY KEY (seller_uid, channel);


--
-- Name: channel_sync_jobs channel_sync_jobs_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.channel_sync_jobs
    ADD CONSTRAINT channel_sync_jobs_pkey PRIMARY KEY (id);


--
-- Name: expansion_languages expansion_languages_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.expansion_languages
    ADD CONSTRAINT expansion_languages_pkey PRIMARY KEY (expansion_id, language);


--
-- Name: expansion_release_languages expansion_release_languages_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.expansion_release_languages
    ADD CONSTRAINT expansion_release_languages_pkey PRIMARY KEY (expansion_id, language);


--
-- Name: flutter_debug_logs flutter_debug_logs_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.flutter_debug_logs
    ADD CONSTRAINT flutter_debug_logs_pkey PRIMARY KEY (id);


--
-- Name: fx_rates_daily fx_rates_daily_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.fx_rates_daily
    ADD CONSTRAINT fx_rates_daily_pkey PRIMARY KEY (day, base, quote);


--
-- Name: google_merchant_products google_merchant_products_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.google_merchant_products
    ADD CONSTRAINT google_merchant_products_pkey PRIMARY KEY (listing_id, currency);


--
-- Name: limitless_marketplace_expansion_blueprints limitless_marketplace_expansion_blueprints_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.limitless_marketplace_expansion_blueprints
    ADD CONSTRAINT limitless_marketplace_expansion_blueprints_pkey PRIMARY KEY (expansion_key, blueprint_id);


--
-- Name: limitless_marketplace_expansions limitless_marketplace_expansions_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.limitless_marketplace_expansions
    ADD CONSTRAINT limitless_marketplace_expansions_pkey PRIMARY KEY (expansion_key);


--
-- Name: limitless_players limitless_players_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.limitless_players
    ADD CONSTRAINT limitless_players_pkey PRIMARY KEY (player_id);


--
-- Name: limitless_public_cards limitless_public_cards_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.limitless_public_cards
    ADD CONSTRAINT limitless_public_cards_pkey PRIMARY KEY (card_id);


--
-- Name: limitless_public_deck_core_cards limitless_public_deck_core_cards_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.limitless_public_deck_core_cards
    ADD CONSTRAINT limitless_public_deck_core_cards_pkey PRIMARY KEY (deck_id, card_key);


--
-- Name: limitless_public_deck_players limitless_public_deck_players_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.limitless_public_deck_players
    ADD CONSTRAINT limitless_public_deck_players_pkey PRIMARY KEY (deck_id, player_id);


--
-- Name: limitless_public_deck_results limitless_public_deck_results_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.limitless_public_deck_results
    ADD CONSTRAINT limitless_public_deck_results_pkey PRIMARY KEY (deck_id, tournament_id, "placing", player_name);


--
-- Name: limitless_public_decklist_cards limitless_public_decklist_cards_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.limitless_public_decklist_cards
    ADD CONSTRAINT limitless_public_decklist_cards_pkey PRIMARY KEY (decklist_id, section, card_key);


--
-- Name: limitless_public_decklists limitless_public_decklists_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.limitless_public_decklists
    ADD CONSTRAINT limitless_public_decklists_pkey PRIMARY KEY (decklist_id);


--
-- Name: limitless_public_decks limitless_public_decks_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.limitless_public_decks
    ADD CONSTRAINT limitless_public_decks_pkey PRIMARY KEY (deck_id);


--
-- Name: limitless_public_meta limitless_public_meta_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.limitless_public_meta
    ADD CONSTRAINT limitless_public_meta_pkey PRIMARY KEY (key);


--
-- Name: limitless_public_posts limitless_public_posts_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.limitless_public_posts
    ADD CONSTRAINT limitless_public_posts_pkey PRIMARY KEY (slug);


--
-- Name: limitless_public_sets limitless_public_sets_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.limitless_public_sets
    ADD CONSTRAINT limitless_public_sets_pkey PRIMARY KEY (set_code);


--
-- Name: limitless_public_tools limitless_public_tools_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.limitless_public_tools
    ADD CONSTRAINT limitless_public_tools_pkey PRIMARY KEY (tool_id);


--
-- Name: limitless_public_tournament_standings limitless_public_tournament_standings_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.limitless_public_tournament_standings
    ADD CONSTRAINT limitless_public_tournament_standings_pkey PRIMARY KEY (tournament_id, "placing", player_name);


--
-- Name: limitless_public_tournaments limitless_public_tournaments_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.limitless_public_tournaments
    ADD CONSTRAINT limitless_public_tournaments_pkey PRIMARY KEY (tournament_id);


--
-- Name: marketplace_ambassador_contributions marketplace_ambassador_contributions_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_ambassador_contributions
    ADD CONSTRAINT marketplace_ambassador_contributions_pkey PRIMARY KEY (id);


--
-- Name: marketplace_artist_debug_skips marketplace_artist_debug_skips_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_artist_debug_skips
    ADD CONSTRAINT marketplace_artist_debug_skips_pkey PRIMARY KEY (id);


--
-- Name: marketplace_artist_profiles marketplace_artist_profiles_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_artist_profiles
    ADD CONSTRAINT marketplace_artist_profiles_pkey PRIMARY KEY (normalized_artist);


--
-- Name: marketplace_artist_summary marketplace_artist_summary_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_artist_summary
    ADD CONSTRAINT marketplace_artist_summary_pkey PRIMARY KEY (normalized_artist);


--
-- Name: marketplace_associates marketplace_associates_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_associates
    ADD CONSTRAINT marketplace_associates_pkey PRIMARY KEY (email);


--
-- Name: marketplace_blueprint_artists marketplace_blueprint_artists_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_blueprint_artists
    ADD CONSTRAINT marketplace_blueprint_artists_pkey PRIMARY KEY (blueprint_id);


--
-- Name: marketplace_blueprint_classification_overrides marketplace_blueprint_classification_overrides_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_blueprint_classification_overrides
    ADD CONSTRAINT marketplace_blueprint_classification_overrides_pkey PRIMARY KEY (blueprint_id);


--
-- Name: marketplace_blueprint_price_summary marketplace_blueprint_price_summary_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_blueprint_price_summary
    ADD CONSTRAINT marketplace_blueprint_price_summary_pkey PRIMARY KEY (blueprint_id);


--
-- Name: marketplace_blueprint_tcg_metadata marketplace_blueprint_tcg_metadata_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_blueprint_tcg_metadata
    ADD CONSTRAINT marketplace_blueprint_tcg_metadata_pkey PRIMARY KEY (blueprint_id);


--
-- Name: marketplace_buy_order_fills marketplace_buy_order_fills_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_buy_order_fills
    ADD CONSTRAINT marketplace_buy_order_fills_pkey PRIMARY KEY (id);


--
-- Name: marketplace_buy_orders marketplace_buy_orders_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_buy_orders
    ADD CONSTRAINT marketplace_buy_orders_pkey PRIMARY KEY (id);


--
-- Name: marketplace_card_cart_analytics marketplace_card_cart_analytics_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_cart_analytics
    ADD CONSTRAINT marketplace_card_cart_analytics_pkey PRIMARY KEY (blueprint_id);


--
-- Name: marketplace_card_cart_users marketplace_card_cart_users_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_cart_users
    ADD CONSTRAINT marketplace_card_cart_users_pkey PRIMARY KEY (blueprint_id, holder_key);


--
-- Name: marketplace_card_daily_median marketplace_card_daily_median_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_daily_median
    ADD CONSTRAINT marketplace_card_daily_median_pkey PRIMARY KEY (card_id);


--
-- Name: marketplace_card_events marketplace_card_events_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_events
    ADD CONSTRAINT marketplace_card_events_pkey PRIMARY KEY (id);


--
-- Name: marketplace_card_name_translations marketplace_card_name_translations_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_name_translations
    ADD CONSTRAINT marketplace_card_name_translations_pkey PRIMARY KEY (language, name);


--
-- Name: marketplace_card_names marketplace_card_names_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_names
    ADD CONSTRAINT marketplace_card_names_pkey PRIMARY KEY (name);


--
-- Name: marketplace_card_nickname_hits marketplace_card_nickname_hits_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_nickname_hits
    ADD CONSTRAINT marketplace_card_nickname_hits_pkey PRIMARY KEY (card_id, nickname);


--
-- Name: marketplace_card_nicknames marketplace_card_nicknames_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_nicknames
    ADD CONSTRAINT marketplace_card_nicknames_pkey PRIMARY KEY (normalized_nickname, card_name, expansion_name, card_number);


--
-- Name: marketplace_card_ocr marketplace_card_ocr_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_ocr
    ADD CONSTRAINT marketplace_card_ocr_pkey PRIMARY KEY (card_id);


--
-- Name: marketplace_card_pipeline_notes marketplace_card_pipeline_notes_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_pipeline_notes
    ADD CONSTRAINT marketplace_card_pipeline_notes_pkey PRIMARY KEY (blueprint_id, facet);


--
-- Name: marketplace_card_tiles marketplace_card_tiles_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_tiles
    ADD CONSTRAINT marketplace_card_tiles_pkey PRIMARY KEY (card_id);


--
-- Name: marketplace_card_url_hash4 marketplace_card_url_hash4_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_url_hash4
    ADD CONSTRAINT marketplace_card_url_hash4_pkey PRIMARY KEY (card_id);


--
-- Name: marketplace_card_urls marketplace_card_urls_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_urls
    ADD CONSTRAINT marketplace_card_urls_pkey PRIMARY KEY (card_id);


--
-- Name: marketplace_card_variations marketplace_card_variations_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_variations
    ADD CONSTRAINT marketplace_card_variations_pkey PRIMARY KEY (card_id, variation_key);


--
-- Name: marketplace_card_versions marketplace_card_versions_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_versions
    ADD CONSTRAINT marketplace_card_versions_pkey PRIMARY KEY (card_id);


--
-- Name: marketplace_card_watchlist_analytics marketplace_card_watchlist_analytics_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_watchlist_analytics
    ADD CONSTRAINT marketplace_card_watchlist_analytics_pkey PRIMARY KEY (blueprint_id);


--
-- Name: marketplace_card_watchlist_users marketplace_card_watchlist_users_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_watchlist_users
    ADD CONSTRAINT marketplace_card_watchlist_users_pkey PRIMARY KEY (blueprint_id, user_uid);


--
-- Name: marketplace_card_weights marketplace_card_weights_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_weights
    ADD CONSTRAINT marketplace_card_weights_pkey PRIMARY KEY (card_id);


--
-- Name: marketplace_cards marketplace_cards_ct_id_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_cards
    ADD CONSTRAINT marketplace_cards_ct_id_key UNIQUE (ct_id);


--
-- Name: marketplace_cards marketplace_cards_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_cards
    ADD CONSTRAINT marketplace_cards_pkey PRIMARY KEY (card_id);


--
-- Name: marketplace_cardtrader_1dr_assets marketplace_cardtrader_1dr_assets_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_cardtrader_1dr_assets
    ADD CONSTRAINT marketplace_cardtrader_1dr_assets_pkey PRIMARY KEY (seller_uid, ct_product_id);


--
-- Name: marketplace_cardtrader_consolidations marketplace_cardtrader_consolidations_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_cardtrader_consolidations
    ADD CONSTRAINT marketplace_cardtrader_consolidations_pkey PRIMARY KEY (seller_uid, kept_product_id);


--
-- Name: marketplace_cardtrader_import_jobs marketplace_cardtrader_import_jobs_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_cardtrader_import_jobs
    ADD CONSTRAINT marketplace_cardtrader_import_jobs_pkey PRIMARY KEY (job_id);


--
-- Name: marketplace_cardtrader_product_links marketplace_cardtrader_product_links_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_cardtrader_product_links
    ADD CONSTRAINT marketplace_cardtrader_product_links_pkey PRIMARY KEY (seller_uid, ct_product_id);


--
-- Name: marketplace_cardtrader_seller_sync marketplace_cardtrader_seller_sync_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_cardtrader_seller_sync
    ADD CONSTRAINT marketplace_cardtrader_seller_sync_pkey PRIMARY KEY (seller_uid);


--
-- Name: marketplace_checkout_holds marketplace_checkout_holds_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_checkout_holds
    ADD CONSTRAINT marketplace_checkout_holds_pkey PRIMARY KEY (order_id, listing_id);


--
-- Name: marketplace_cm_expansion_rules marketplace_cm_expansion_rules_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_cm_expansion_rules
    ADD CONSTRAINT marketplace_cm_expansion_rules_pkey PRIMARY KEY (expansion_name, cardmarket_locale, applies_to_card_type);


--
-- Name: marketplace_cm_product_parsing marketplace_cm_product_parsing_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_cm_product_parsing
    ADD CONSTRAINT marketplace_cm_product_parsing_pkey PRIMARY KEY (blueprint_id, cardmarket_locale);


--
-- Name: marketplace_cm_refinement_log marketplace_cm_refinement_log_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_cm_refinement_log
    ADD CONSTRAINT marketplace_cm_refinement_log_pkey PRIMARY KEY (id);


--
-- Name: marketplace_cm_scrape_observations marketplace_cm_scrape_observations_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_cm_scrape_observations
    ADD CONSTRAINT marketplace_cm_scrape_observations_pkey PRIMARY KEY (id);


--
-- Name: marketplace_cm_verified_links marketplace_cm_verified_links_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_cm_verified_links
    ADD CONSTRAINT marketplace_cm_verified_links_pkey PRIMARY KEY (blueprint_id, cardmarket_locale);


--
-- Name: marketplace_expansion_aliases marketplace_expansion_aliases_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_expansion_aliases
    ADD CONSTRAINT marketplace_expansion_aliases_pkey PRIMARY KEY (normalized_alias, normalized_expansion_name);


--
-- Name: marketplace_expansion_numbers marketplace_expansion_numbers_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_expansion_numbers
    ADD CONSTRAINT marketplace_expansion_numbers_pkey PRIMARY KEY (card_number);


--
-- Name: marketplace_hot_blueprints marketplace_hot_blueprints_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_hot_blueprints
    ADD CONSTRAINT marketplace_hot_blueprints_pkey PRIMARY KEY (blueprint_id);


--
-- Name: marketplace_leftover_art_layouts marketplace_leftover_art_layouts_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_leftover_art_layouts
    ADD CONSTRAINT marketplace_leftover_art_layouts_pkey PRIMARY KEY (ct_id);


--
-- Name: marketplace_leftover_art_shades marketplace_leftover_art_shades_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_leftover_art_shades
    ADD CONSTRAINT marketplace_leftover_art_shades_pkey PRIMARY KEY (ct_id);


--
-- Name: marketplace_leftover_lang_scans marketplace_leftover_lang_scans_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_leftover_lang_scans
    ADD CONSTRAINT marketplace_leftover_lang_scans_pkey PRIMARY KEY (ct_id, language);


--
-- Name: marketplace_list_snapshots marketplace_list_snapshots_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_list_snapshots
    ADD CONSTRAINT marketplace_list_snapshots_pkey PRIMARY KEY (kind, key);


--
-- Name: marketplace_listing_stats_daily marketplace_listing_stats_daily_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_listing_stats_daily
    ADD CONSTRAINT marketplace_listing_stats_daily_pkey PRIMARY KEY (card_id, observed_day, source);


--
-- Name: marketplace_name_ngrams marketplace_name_ngrams_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_name_ngrams
    ADD CONSTRAINT marketplace_name_ngrams_pkey PRIMARY KEY (card_id, language, source, chunk, chunk_position);


--
-- Name: marketplace_outbox marketplace_outbox_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_outbox
    ADD CONSTRAINT marketplace_outbox_pkey PRIMARY KEY (id);


--
-- Name: marketplace_page_snapshots marketplace_page_snapshots_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_page_snapshots
    ADD CONSTRAINT marketplace_page_snapshots_pkey PRIMARY KEY (kind, key);


--
-- Name: marketplace_price_observations marketplace_price_observations_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_price_observations
    ADD CONSTRAINT marketplace_price_observations_pkey PRIMARY KEY (id);


--
-- Name: marketplace_query_chunk_events marketplace_query_chunk_events_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_query_chunk_events
    ADD CONSTRAINT marketplace_query_chunk_events_pkey PRIMARY KEY (language, chunk, next_chunk, event_type);


--
-- Name: marketplace_rails marketplace_rails_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_rails
    ADD CONSTRAINT marketplace_rails_pkey PRIMARY KEY (id);


--
-- Name: marketplace_rarities marketplace_rarities_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_rarities
    ADD CONSTRAINT marketplace_rarities_pkey PRIMARY KEY (rarity);


--
-- Name: marketplace_rate_limits marketplace_rate_limits_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_rate_limits
    ADD CONSTRAINT marketplace_rate_limits_pkey PRIMARY KEY (bucket, window_start);


--
-- Name: marketplace_safe_items marketplace_safe_items_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_safe_items
    ADD CONSTRAINT marketplace_safe_items_pkey PRIMARY KEY (id);


--
-- Name: marketplace_search_candidates marketplace_search_candidates_ct_id_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_search_candidates
    ADD CONSTRAINT marketplace_search_candidates_ct_id_key UNIQUE (ct_id);


--
-- Name: marketplace_search_candidates marketplace_search_candidates_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_search_candidates
    ADD CONSTRAINT marketplace_search_candidates_pkey PRIMARY KEY (card_id);


--
-- Name: marketplace_seller_books marketplace_seller_books_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_seller_books
    ADD CONSTRAINT marketplace_seller_books_pkey PRIMARY KEY (seller_uid, game);


--
-- Name: marketplace_set_card_counts marketplace_set_card_counts_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_set_card_counts
    ADD CONSTRAINT marketplace_set_card_counts_pkey PRIMARY KEY (set_name);


--
-- Name: marketplace_trainers marketplace_trainers_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_trainers
    ADD CONSTRAINT marketplace_trainers_pkey PRIMARY KEY (trainer_name);


--
-- Name: marketplace_user_carts marketplace_user_carts_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_user_carts
    ADD CONSTRAINT marketplace_user_carts_pkey PRIMARY KEY (user_uid);


--
-- Name: marketplace_user_listing_events marketplace_user_listing_events_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_user_listing_events
    ADD CONSTRAINT marketplace_user_listing_events_pkey PRIMARY KEY (id);


--
-- Name: marketplace_user_listings marketplace_user_listings_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_user_listings
    ADD CONSTRAINT marketplace_user_listings_pkey PRIMARY KEY (id);


--
-- Name: marketplace_user_recents marketplace_user_recents_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_user_recents
    ADD CONSTRAINT marketplace_user_recents_pkey PRIMARY KEY (user_uid, game);


--
-- Name: marketplace_ux_events marketplace_ux_events_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_ux_events
    ADD CONSTRAINT marketplace_ux_events_pkey PRIMARY KEY (id);


--
-- Name: marketplace_variations marketplace_variations_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_variations
    ADD CONSTRAINT marketplace_variations_pkey PRIMARY KEY (variation_key);


--
-- Name: marketplace_visual_kind marketplace_visual_kind_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_visual_kind
    ADD CONSTRAINT marketplace_visual_kind_pkey PRIMARY KEY (ct_id);


--
-- Name: news_events news_events_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.news_events
    ADD CONSTRAINT news_events_pkey PRIMARY KEY (id);


--
-- Name: poko_discord_links poko_discord_links_discord_user_id_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.poko_discord_links
    ADD CONSTRAINT poko_discord_links_discord_user_id_key UNIQUE (discord_user_id);


--
-- Name: poko_discord_links poko_discord_links_firebase_uid_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.poko_discord_links
    ADD CONSTRAINT poko_discord_links_firebase_uid_key UNIQUE (firebase_uid);


--
-- Name: poko_discord_links poko_discord_links_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.poko_discord_links
    ADD CONSTRAINT poko_discord_links_pkey PRIMARY KEY (id);


--
-- Name: poko_telegram_link_codes poko_telegram_link_codes_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.poko_telegram_link_codes
    ADD CONSTRAINT poko_telegram_link_codes_pkey PRIMARY KEY (code_hash);


--
-- Name: poko_telegram_links poko_telegram_links_firebase_uid_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.poko_telegram_links
    ADD CONSTRAINT poko_telegram_links_firebase_uid_key UNIQUE (firebase_uid);


--
-- Name: poko_telegram_links poko_telegram_links_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.poko_telegram_links
    ADD CONSTRAINT poko_telegram_links_pkey PRIMARY KEY (id);


--
-- Name: poko_telegram_links poko_telegram_links_telegram_user_id_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.poko_telegram_links
    ADD CONSTRAINT poko_telegram_links_telegram_user_id_key UNIQUE (telegram_user_id);


--
-- Name: poko_user_personal_snapshot poko_user_personal_snapshot_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.poko_user_personal_snapshot
    ADD CONSTRAINT poko_user_personal_snapshot_pkey PRIMARY KEY (firebase_uid);


--
-- Name: pokoin_card_version_groups pokoin_card_version_groups_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.pokoin_card_version_groups
    ADD CONSTRAINT pokoin_card_version_groups_pkey PRIMARY KEY (gameplay_name);


--
-- Name: pokoin_expansion_name_sort pokoin_expansion_name_sort_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.pokoin_expansion_name_sort
    ADD CONSTRAINT pokoin_expansion_name_sort_pkey PRIMARY KEY (expansion_name);


--
-- Name: pokoin_pokedex_name_sort pokoin_pokedex_name_sort_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.pokoin_pokedex_name_sort
    ADD CONSTRAINT pokoin_pokedex_name_sort_pkey PRIMARY KEY (name);


--
-- Name: pokoin_pokemon_blueprints pokoin_pokemon_blueprints_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.pokoin_pokemon_blueprints
    ADD CONSTRAINT pokoin_pokemon_blueprints_pkey PRIMARY KEY (id);


--
-- Name: pokoin_pokemon_expansions pokoin_pokemon_expansions_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.pokoin_pokemon_expansions
    ADD CONSTRAINT pokoin_pokemon_expansions_pkey PRIMARY KEY (normalized_name);


--
-- Name: pokoin_printing_cm_links pokoin_printing_cm_links_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.pokoin_printing_cm_links
    ADD CONSTRAINT pokoin_printing_cm_links_pkey PRIMARY KEY (public_id);


--
-- Name: pokoin_version_sets pokoin_version_sets_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.pokoin_version_sets
    ADD CONSTRAINT pokoin_version_sets_pkey PRIMARY KEY (version);


--
-- Name: rarity_languages rarity_languages_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.rarity_languages
    ADD CONSTRAINT rarity_languages_pkey PRIMARY KEY (rarity, language);


--
-- Name: scan_batches scan_batches_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.scan_batches
    ADD CONSTRAINT scan_batches_pkey PRIMARY KEY (id);


--
-- Name: scan_items scan_items_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.scan_items
    ADD CONSTRAINT scan_items_pkey PRIMARY KEY (id);


--
-- Name: scan_items scan_items_scan_event_id_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.scan_items
    ADD CONSTRAINT scan_items_scan_event_id_key UNIQUE (scan_event_id);


--
-- Name: scan_pairings scan_pairings_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.scan_pairings
    ADD CONSTRAINT scan_pairings_pkey PRIMARY KEY (pin);


--
-- Name: scan_pairings scan_pairings_qr_secret_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.scan_pairings
    ADD CONSTRAINT scan_pairings_qr_secret_key UNIQUE (qr_secret);


--
-- Name: scan_pairings scan_pairings_session_id_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.scan_pairings
    ADD CONSTRAINT scan_pairings_session_id_key UNIQUE (session_id);


--
-- Name: scan_rate_limits scan_rate_limits_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.scan_rate_limits
    ADD CONSTRAINT scan_rate_limits_pkey PRIMARY KEY (bucket, window_start);


--
-- Name: scan_sessions scan_sessions_phone_token_hash_key; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.scan_sessions
    ADD CONSTRAINT scan_sessions_phone_token_hash_key UNIQUE (phone_token_hash);


--
-- Name: scan_sessions scan_sessions_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.scan_sessions
    ADD CONSTRAINT scan_sessions_pkey PRIMARY KEY (id);


--
-- Name: seller_api_events seller_api_events_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.seller_api_events
    ADD CONSTRAINT seller_api_events_pkey PRIMARY KEY (id);


--
-- Name: seller_api_grants seller_api_grants_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.seller_api_grants
    ADD CONSTRAINT seller_api_grants_pkey PRIMARY KEY (id);


--
-- Name: seller_api_listing_keys seller_api_listing_keys_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.seller_api_listing_keys
    ADD CONSTRAINT seller_api_listing_keys_pkey PRIMARY KEY (grant_id, idempotency_key);


--
-- Name: seller_channel_devices seller_channel_devices_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.seller_channel_devices
    ADD CONSTRAINT seller_channel_devices_pkey PRIMARY KEY (id);


--
-- Name: seller_pricing_drop_alerts seller_pricing_drop_alerts_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.seller_pricing_drop_alerts
    ADD CONSTRAINT seller_pricing_drop_alerts_pkey PRIMARY KEY (id);


--
-- Name: seller_pricing_group_members seller_pricing_group_members_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.seller_pricing_group_members
    ADD CONSTRAINT seller_pricing_group_members_pkey PRIMARY KEY (listing_id);


--
-- Name: seller_pricing_groups seller_pricing_groups_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.seller_pricing_groups
    ADD CONSTRAINT seller_pricing_groups_pkey PRIMARY KEY (id);


--
-- Name: seller_webhook_deliveries seller_webhook_deliveries_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.seller_webhook_deliveries
    ADD CONSTRAINT seller_webhook_deliveries_pkey PRIMARY KEY (id);


--
-- Name: tcgnotify_price_guide tcgnotify_price_guide_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.tcgnotify_price_guide
    ADD CONSTRAINT tcgnotify_price_guide_pkey PRIMARY KEY (game, id_product, day);


--
-- Name: tcgnotify_price_guide_runs tcgnotify_price_guide_runs_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.tcgnotify_price_guide_runs
    ADD CONSTRAINT tcgnotify_price_guide_runs_pkey PRIMARY KEY (game, day);


--
-- Name: assistant_user_current_pages_session_recent_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX assistant_user_current_pages_session_recent_idx ON public.assistant_user_current_pages USING btree (session_id, updated_at DESC);


--
-- Name: assistant_user_current_pages_user_recent_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX assistant_user_current_pages_user_recent_idx ON public.assistant_user_current_pages USING btree (user_uid, updated_at DESC) WHERE (user_uid <> ''::text);


--
-- Name: card_name_languages_language_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX card_name_languages_language_idx ON public.card_name_languages USING btree (language, localized_name);


--
-- Name: cardmarket_offer_daily_day_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardmarket_offer_daily_day_idx ON public.cardmarket_offer_daily USING btree (day, cm_product_id);


--
-- Name: cardmarket_offer_minimums_product_covering_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardmarket_offer_minimums_product_covering_idx ON public.cardmarket_offer_minimums USING btree (cm_product_id, observed_at DESC) INCLUDE (seller_type, condition, language, finish, first_edition, min_cents, offers, counts_complete);


--
-- Name: cardrails_auth_codes_expires_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardrails_auth_codes_expires_idx ON public.cardrails_auth_codes USING btree (expires_at);


--
-- Name: cardtrader_blueprint_daily_analytics_blueprint_day_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_blueprint_daily_analytics_blueprint_day_idx ON public.cardtrader_blueprint_daily_analytics USING btree (blueprint_id, observed_day DESC);


--
-- Name: cardtrader_blueprint_daily_analytics_hot_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_blueprint_daily_analytics_hot_idx ON public.cardtrader_blueprint_daily_analytics USING btree (observed_day DESC, sold_count DESC, listed_quantity DESC, sell_through_rate DESC);


--
-- Name: cardtrader_blueprint_listing_cache_available_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_blueprint_listing_cache_available_idx ON public.cardtrader_blueprint_listing_cache USING btree (blueprint_id) WHERE ((eligible_listing_count > 0) AND (cheapest_price_pkn IS NOT NULL));


--
-- Name: cardtrader_blueprint_listing_cache_pokoin_available_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_blueprint_listing_cache_pokoin_available_idx ON public.cardtrader_blueprint_listing_cache USING btree (pokoin_card_id) WHERE ((provider = ANY (ARRAY['cardtrader'::text, 'pokoin_native'::text])) AND (pokoin_card_id <> ''::text) AND (eligible_listing_count > 0) AND (cheapest_price_pkn IS NOT NULL));


--
-- Name: cardtrader_blueprint_listing_cache_provider_updated_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_blueprint_listing_cache_provider_updated_idx ON public.cardtrader_blueprint_listing_cache USING btree (provider, updated_at DESC);


--
-- Name: cardtrader_blueprint_population_day_qty_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_blueprint_population_day_qty_idx ON public.cardtrader_blueprint_population_daily USING btree (observed_day DESC, listed_quantity DESC);


--
-- Name: cardtrader_facet_prices_card_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_facet_prices_card_idx ON public.cardtrader_facet_prices USING btree (card_id);


--
-- Name: cardtrader_market_listing_removed_blueprint_day_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_market_listing_removed_blueprint_day_idx ON public.cardtrader_market_listing_removed_history USING btree (COALESCE(blueprint_id, cardtrader_blueprint_id), removed_day DESC);


--
-- Name: cardtrader_market_listing_removed_once_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX cardtrader_market_listing_removed_once_idx ON public.cardtrader_market_listing_removed_history USING btree (provider, external_listing_id, removed_day);


--
-- Name: cardtrader_market_listing_removed_reason_day_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_market_listing_removed_reason_day_idx ON public.cardtrader_market_listing_removed_history USING btree (archive_reason, removed_day DESC);


--
-- Name: cardtrader_market_listing_removed_seller_day_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_market_listing_removed_seller_day_idx ON public.cardtrader_market_listing_removed_history USING btree (seller_account_id, removed_day DESC) WHERE (seller_account_id <> ''::text);


--
-- Name: cardtrader_market_listing_snapshots_blueprint_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_market_listing_snapshots_blueprint_idx ON public.cardtrader_market_listing_snapshots USING btree (COALESCE(blueprint_id, cardtrader_blueprint_id), last_seen_at DESC);


--
-- Name: cardtrader_market_listing_snapshots_product_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_market_listing_snapshots_product_idx ON public.cardtrader_market_listing_snapshots USING btree (provider, external_product_id) WHERE (external_product_id <> ''::text);


--
-- Name: cardtrader_market_listing_snapshots_seller_bp_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_market_listing_snapshots_seller_bp_idx ON public.cardtrader_market_listing_snapshots USING btree (seller_account_id, COALESCE(blueprint_id, cardtrader_blueprint_id), last_seen_at DESC) WHERE ((seller_account_id <> ''::text) AND (quantity > 0));


--
-- Name: cardtrader_market_listing_snapshots_seller_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_market_listing_snapshots_seller_idx ON public.cardtrader_market_listing_snapshots USING btree (seller_account_id, last_seen_at DESC) WHERE (seller_account_id <> ''::text);


--
-- Name: cardtrader_market_listing_snapshots_seller_name_lc_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_market_listing_snapshots_seller_name_lc_idx ON public.cardtrader_market_listing_snapshots USING btree (lower(seller_account_name), last_seen_at DESC);


--
-- Name: cardtrader_removed_history_status_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_removed_history_status_idx ON public.cardtrader_market_listing_removed_history USING btree (status, removed_day);


--
-- Name: cardtrader_seller_stock_daily_uname_lower_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_seller_stock_daily_uname_lower_idx ON ONLY public.cardtrader_seller_stock_daily USING btree (lower(username), snapshot_date DESC);


--
-- Name: cardtrader_seller_stock_daily_uname_trgm_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_seller_stock_daily_uname_trgm_idx ON ONLY public.cardtrader_seller_stock_daily USING gin (username public.gin_trgm_ops);


--
-- Name: cardtrader_seller_stock_daily_game_ask_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_seller_stock_daily_game_ask_idx ON ONLY public.cardtrader_seller_stock_daily USING btree (game_id, asking_total_cents DESC);


--
-- Name: cardtrader_seller_stock_daily_country_game_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_seller_stock_daily_country_game_idx ON ONLY public.cardtrader_seller_stock_daily USING btree (country_code, game_id, asking_total_cents DESC);


--
-- Name: cardtrader_seller_vacation_active_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_seller_vacation_active_idx ON public.cardtrader_seller_vacation USING btree (provider, last_seen_at DESC) WHERE on_vacation;


--
-- Name: cardtrader_snapshots_first_seen_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_snapshots_first_seen_idx ON public.cardtrader_market_listing_snapshots USING btree (first_seen_at);


--
-- Name: cardtrader_sold_daily_blueprint_day_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_sold_daily_blueprint_day_idx ON public.cardtrader_sold_daily USING btree (blueprint_id, observed_day);


--
-- Name: cardtrader_sold_daily_observed_day_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_sold_daily_observed_day_idx ON public.cardtrader_sold_daily USING btree (observed_day DESC, blueprint_id);


--
-- Name: cardtrader_zero_picks_live_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX cardtrader_zero_picks_live_key ON public.cardtrader_zero_picks USING btree (seller_uid, order_id, item_id, listing_id) WHERE (state = 'picked'::text);


--
-- Name: cardtrader_zero_picks_order_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_zero_picks_order_idx ON public.cardtrader_zero_picks USING btree (seller_uid, order_id) WHERE (state = 'picked'::text);


--
-- Name: cardtrader_zero_picks_seller_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX cardtrader_zero_picks_seller_idx ON public.cardtrader_zero_picks USING btree (seller_uid, picked_at DESC, id DESC) WHERE (state = 'picked'::text);


--
-- Name: channel_listing_links_external_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX channel_listing_links_external_idx ON public.channel_listing_links USING btree (seller_uid, channel, external_id);


--
-- Name: channel_orders_seller_placed_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX channel_orders_seller_placed_idx ON public.channel_orders USING btree (seller_uid, placed_at DESC);


--
-- Name: channel_sync_jobs_claim_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX channel_sync_jobs_claim_idx ON public.channel_sync_jobs USING btree (seller_uid, channel, available_at, id) WHERE (status = ANY (ARRAY['pending'::text, 'claimed'::text]));


--
-- Name: channel_sync_jobs_open_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX channel_sync_jobs_open_key ON public.channel_sync_jobs USING btree (seller_uid, channel, kind, listing_key) WHERE (status = 'pending'::text);


--
-- Name: channel_sync_jobs_skipped_disabled_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX channel_sync_jobs_skipped_disabled_key ON public.channel_sync_jobs USING btree (seller_uid, channel, kind, listing_key) WHERE ((status = 'skipped'::text) AND (skip_reason = 'device_not_enabled'::text));


--
-- Name: expansion_languages_language_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX expansion_languages_language_idx ON public.expansion_languages USING btree (language, localized_name);


--
-- Name: flutter_debug_logs_category_recent_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX flutter_debug_logs_category_recent_idx ON public.flutter_debug_logs USING btree (category, received_at DESC);


--
-- Name: flutter_debug_logs_path_recent_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX flutter_debug_logs_path_recent_idx ON public.flutter_debug_logs USING btree (route_path, received_at DESC);


--
-- Name: flutter_debug_logs_recent_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX flutter_debug_logs_recent_idx ON public.flutter_debug_logs USING btree (received_at DESC, id DESC);


--
-- Name: flutter_debug_logs_session_recent_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX flutter_debug_logs_session_recent_idx ON public.flutter_debug_logs USING btree (session_id, received_at DESC);


--
-- Name: flutter_debug_logs_user_recent_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX flutter_debug_logs_user_recent_idx ON public.flutter_debug_logs USING btree (debug_user_uid, received_at DESC);


--
-- Name: google_merchant_products_status_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX google_merchant_products_status_idx ON public.google_merchant_products USING btree (status, updated_at);


--
-- Name: idx_ct_sync_decisions_seller_state; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX idx_ct_sync_decisions_seller_state ON public.cardtrader_sync_decisions USING btree (seller_uid, decision, notified_at);


--
-- Name: idx_pricing_drop_alerts_batch; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX idx_pricing_drop_alerts_batch ON public.seller_pricing_drop_alerts USING btree (seller_uid, batch_id);


--
-- Name: idx_pricing_drop_alerts_seller_status; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX idx_pricing_drop_alerts_seller_status ON public.seller_pricing_drop_alerts USING btree (seller_uid, status, created_at DESC);


--
-- Name: limitless_marketplace_expansion_blueprints_blueprint_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_marketplace_expansion_blueprints_blueprint_idx ON public.limitless_marketplace_expansion_blueprints USING btree (blueprint_id);


--
-- Name: limitless_marketplace_expansion_blueprints_card_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_marketplace_expansion_blueprints_card_idx ON public.limitless_marketplace_expansion_blueprints USING btree (card_id);


--
-- Name: limitless_marketplace_expansion_blueprints_lookup_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_marketplace_expansion_blueprints_lookup_idx ON public.limitless_marketplace_expansion_blueprints USING btree (lower(set_code), normalized_collector_number, lower(card_name));


--
-- Name: limitless_marketplace_expansion_blueprints_source_card_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_marketplace_expansion_blueprints_source_card_idx ON public.limitless_marketplace_expansion_blueprints USING btree (source_card_id) WHERE (source_card_id <> ''::text);


--
-- Name: limitless_marketplace_expansions_aliases_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_marketplace_expansions_aliases_idx ON public.limitless_marketplace_expansions USING gin (aliases);


--
-- Name: limitless_marketplace_expansions_limitless_code_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_marketplace_expansions_limitless_code_idx ON public.limitless_marketplace_expansions USING btree (lower(limitless_expansion_code)) WHERE (limitless_expansion_code <> ''::text);


--
-- Name: limitless_marketplace_expansions_name_unique_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX limitless_marketplace_expansions_name_unique_idx ON public.limitless_marketplace_expansions USING btree (normalized_pokoin_expansion_name, normalized_limitless_expansion_name);


--
-- Name: limitless_marketplace_expansions_pokoin_code_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_marketplace_expansions_pokoin_code_idx ON public.limitless_marketplace_expansions USING btree (lower(pokoin_expansion_code)) WHERE (pokoin_expansion_code <> ''::text);


--
-- Name: limitless_players_game_points_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_players_game_points_idx ON public.limitless_players USING btree (game_id, (((raw ->> 'points'::text))::integer) DESC NULLS LAST, player_id);


--
-- Name: limitless_players_points_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_players_points_idx ON public.limitless_players USING btree ((((raw ->> 'points'::text))::integer) DESC NULLS LAST, player_id);


--
-- Name: limitless_public_cards_game_set_num_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_cards_game_set_num_idx ON public.limitless_public_cards USING btree (game_id, upper(set_code), normalized_number);


--
-- Name: limitless_public_cards_marketplace_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_cards_marketplace_idx ON public.limitless_public_cards USING btree (marketplace_card_id) WHERE (marketplace_card_id IS NOT NULL);


--
-- Name: limitless_public_cards_name_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_cards_name_idx ON public.limitless_public_cards USING btree (lower(name));


--
-- Name: limitless_public_cards_set_num_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_cards_set_num_idx ON public.limitless_public_cards USING btree (upper(set_code), normalized_number);


--
-- Name: limitless_public_deck_core_cards_game_deck_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_deck_core_cards_game_deck_idx ON public.limitless_public_deck_core_cards USING btree (game_id, deck_id);


--
-- Name: limitless_public_deck_players_game_deck_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_deck_players_game_deck_idx ON public.limitless_public_deck_players USING btree (game_id, deck_id);


--
-- Name: limitless_public_deck_results_deck_date_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_deck_results_deck_date_idx ON public.limitless_public_deck_results USING btree (deck_id, tournament_date DESC NULLS LAST, "placing");


--
-- Name: limitless_public_deck_results_game_deck_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_deck_results_game_deck_idx ON public.limitless_public_deck_results USING btree (game_id, deck_id, tournament_date DESC NULLS LAST);


--
-- Name: limitless_public_decklist_cards_game_list_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_decklist_cards_game_list_idx ON public.limitless_public_decklist_cards USING btree (game_id, decklist_id);


--
-- Name: limitless_public_decklist_cards_set_num_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_decklist_cards_set_num_idx ON public.limitless_public_decklist_cards USING btree (upper(set_code), collector_number);


--
-- Name: limitless_public_decklists_deck_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_decklists_deck_idx ON public.limitless_public_decklists USING btree (deck_id, tournament_date DESC NULLS LAST, "placing");


--
-- Name: limitless_public_decklists_game_deck_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_decklists_game_deck_idx ON public.limitless_public_decklists USING btree (game_id, deck_id);


--
-- Name: limitless_public_decklists_game_tourn_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_decklists_game_tourn_idx ON public.limitless_public_decklists USING btree (game_id, tournament_id);


--
-- Name: limitless_public_decklists_player_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_decklists_player_idx ON public.limitless_public_decklists USING btree (player_id) WHERE (player_id IS NOT NULL);


--
-- Name: limitless_public_decklists_tournament_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_decklists_tournament_idx ON public.limitless_public_decklists USING btree (tournament_id, "placing", decklist_id);


--
-- Name: limitless_public_decks_game_rank_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_decks_game_rank_idx ON public.limitless_public_decks USING btree (game_id, rank, points DESC);


--
-- Name: limitless_public_decks_rank_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_decks_rank_idx ON public.limitless_public_decks USING btree (rank, points DESC);


--
-- Name: limitless_public_meta_game_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_meta_game_idx ON public.limitless_public_meta USING btree (game_id, key);


--
-- Name: limitless_public_posts_date_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_posts_date_idx ON public.limitless_public_posts USING btree (published_date DESC NULLS LAST);


--
-- Name: limitless_public_posts_game_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_posts_game_idx ON public.limitless_public_posts USING btree (game_id, published_date DESC NULLS LAST);


--
-- Name: limitless_public_sets_game_release_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_sets_game_release_idx ON public.limitless_public_sets USING btree (game_id, release_date DESC NULLS LAST, set_code);


--
-- Name: limitless_public_tools_game_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_tools_game_idx ON public.limitless_public_tools USING btree (game_id, tool_id);


--
-- Name: limitless_public_tournament_standings_deck_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_tournament_standings_deck_idx ON public.limitless_public_tournament_standings USING btree (deck_id, tournament_id, "placing");


--
-- Name: limitless_public_tournament_standings_game_tourn_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_tournament_standings_game_tourn_idx ON public.limitless_public_tournament_standings USING btree (game_id, tournament_id, "placing");


--
-- Name: limitless_public_tournament_standings_list_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_tournament_standings_list_idx ON public.limitless_public_tournament_standings USING btree (decklist_id) WHERE (decklist_id IS NOT NULL);


--
-- Name: limitless_public_tournament_standings_player_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_tournament_standings_player_idx ON public.limitless_public_tournament_standings USING btree (player_id, tournament_id) WHERE (player_id IS NOT NULL);


--
-- Name: limitless_public_tournaments_date_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_tournaments_date_idx ON public.limitless_public_tournaments USING btree (tournament_date DESC NULLS LAST, player_count DESC);


--
-- Name: limitless_public_tournaments_game_status_date_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_tournaments_game_status_date_idx ON public.limitless_public_tournaments USING btree (game_id, ((raw ->> 'status'::text)), tournament_date DESC NULLS LAST, player_count DESC);


--
-- Name: limitless_public_tournaments_status_date_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX limitless_public_tournaments_status_date_idx ON public.limitless_public_tournaments USING btree (((raw ->> 'status'::text)), tournament_date DESC NULLS LAST, player_count DESC);


--
-- Name: marketplace_account_dates_created_at_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_account_dates_created_at_idx ON public.marketplace_account_dates USING btree (created_at);


--
-- Name: marketplace_ambassador_contributions_email_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_ambassador_contributions_email_idx ON public.marketplace_ambassador_contributions USING btree (lower(email), verified_at DESC);


--
-- Name: marketplace_artist_debug_skips_recent_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_artist_debug_skips_recent_idx ON public.marketplace_artist_debug_skips USING btree (blueprint_id, debug_uid, debug_email, skipped_at DESC);


--
-- Name: marketplace_artist_profiles_bulbapedia_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_artist_profiles_bulbapedia_idx ON public.marketplace_artist_profiles USING btree (bulbapedia_title) WHERE (bulbapedia_title <> ''::text);


--
-- Name: marketplace_artist_profiles_pocketmonsters_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_artist_profiles_pocketmonsters_idx ON public.marketplace_artist_profiles USING btree (pocketmonsters_id) WHERE (pocketmonsters_id <> ''::text);


--
-- Name: marketplace_artist_profiles_updated_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_artist_profiles_updated_idx ON public.marketplace_artist_profiles USING btree (updated_at DESC);


--
-- Name: marketplace_artist_summary_count_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_artist_summary_count_idx ON public.marketplace_artist_summary USING btree (artist_card_count DESC, artist, artist_slug);


--
-- Name: marketplace_blueprint_artists_card_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_blueprint_artists_card_idx ON public.marketplace_blueprint_artists USING btree (card_id);


--
-- Name: marketplace_blueprint_artists_count_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_blueprint_artists_count_idx ON public.marketplace_blueprint_artists USING btree (normalized_artist, artist_card_count DESC);


--
-- Name: marketplace_blueprint_artists_normalized_artist_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_blueprint_artists_normalized_artist_idx ON public.marketplace_blueprint_artists USING btree (normalized_artist);


--
-- Name: marketplace_blueprint_artists_slug_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_blueprint_artists_slug_idx ON public.marketplace_blueprint_artists USING btree (TRIM(BOTH '-'::text FROM regexp_replace(lower(COALESCE(normalized_artist, ''::text)), '[^a-z0-9]+'::text, '-'::text, 'g'::text)));


--
-- Name: marketplace_blueprint_artists_source_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_blueprint_artists_source_idx ON public.marketplace_blueprint_artists USING btree (source, matched_at DESC);


--
-- Name: marketplace_blueprint_classification_overrides_source_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_blueprint_classification_overrides_source_idx ON public.marketplace_blueprint_classification_overrides USING btree (source, updated_at DESC);


--
-- Name: marketplace_blueprint_tcg_metadata_card_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_blueprint_tcg_metadata_card_idx ON public.marketplace_blueprint_tcg_metadata USING btree (card_id);


--
-- Name: marketplace_blueprint_tcg_metadata_category_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_blueprint_tcg_metadata_category_idx ON public.marketplace_blueprint_tcg_metadata USING btree (category);


--
-- Name: marketplace_blueprint_tcg_metadata_legal_gin_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_blueprint_tcg_metadata_legal_gin_idx ON public.marketplace_blueprint_tcg_metadata USING gin (legal);


--
-- Name: marketplace_blueprint_tcg_metadata_regulation_mark_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_blueprint_tcg_metadata_regulation_mark_idx ON public.marketplace_blueprint_tcg_metadata USING btree (regulation_mark);


--
-- Name: marketplace_blueprint_tcg_metadata_set_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_blueprint_tcg_metadata_set_idx ON public.marketplace_blueprint_tcg_metadata USING btree (set_id, set_name);


--
-- Name: marketplace_blueprint_tcg_metadata_source_updated_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_blueprint_tcg_metadata_source_updated_idx ON public.marketplace_blueprint_tcg_metadata USING btree (source, source_updated_at DESC NULLS LAST, matched_at DESC);


--
-- Name: marketplace_blueprint_tcg_metadata_types_gin_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_blueprint_tcg_metadata_types_gin_idx ON public.marketplace_blueprint_tcg_metadata USING gin (types);


--
-- Name: marketplace_buy_order_fills_listing_uidx; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX marketplace_buy_order_fills_listing_uidx ON public.marketplace_buy_order_fills USING btree (listing_id);


--
-- Name: marketplace_buy_order_fills_order_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_buy_order_fills_order_idx ON public.marketplace_buy_order_fills USING btree (buy_order_id);


--
-- Name: marketplace_buy_orders_buyer_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_buy_orders_buyer_idx ON public.marketplace_buy_orders USING btree (buyer_uid, created_at DESC);


--
-- Name: marketplace_buy_orders_card_open_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_buy_orders_card_open_idx ON public.marketplace_buy_orders USING btree (marketplace_game, card_id) WHERE (status = 'open'::text);


--
-- Name: marketplace_card_cart_analytics_count_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_cart_analytics_count_idx ON public.marketplace_card_cart_analytics USING btree (cart_holder_count DESC, updated_at DESC);


--
-- Name: marketplace_card_cart_users_holder_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_cart_users_holder_idx ON public.marketplace_card_cart_users USING btree (holder_key, updated_at DESC);


--
-- Name: marketplace_card_events_card_recent_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_events_card_recent_idx ON public.marketplace_card_events USING btree (card_id, occurred_at DESC);


--
-- Name: marketplace_card_events_recent_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_events_recent_idx ON public.marketplace_card_events USING btree (occurred_at DESC, card_id);


--
-- Name: marketplace_card_events_user_recent_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_events_user_recent_idx ON public.marketplace_card_events USING btree (user_uid, occurred_at DESC, card_id) WHERE (user_uid IS NOT NULL);


--
-- Name: marketplace_card_name_translations_language_compact_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_name_translations_language_compact_idx ON public.marketplace_card_name_translations USING btree (language, compact_localized_name);


--
-- Name: marketplace_card_name_translations_language_normalized_trgm_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_name_translations_language_normalized_trgm_idx ON public.marketplace_card_name_translations USING gin (normalized_localized_name public.gin_trgm_ops);


--
-- Name: marketplace_card_name_translations_name_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_name_translations_name_idx ON public.marketplace_card_name_translations USING btree (name);


--
-- Name: marketplace_card_names_normalized_trgm_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_names_normalized_trgm_idx ON public.marketplace_card_names USING gin (normalized_name public.gin_trgm_ops);


--
-- Name: marketplace_card_nickname_hits_nick_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_nickname_hits_nick_idx ON public.marketplace_card_nickname_hits USING btree (nickname);


--
-- Name: marketplace_card_nicknames_compact_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_nicknames_compact_idx ON public.marketplace_card_nicknames USING btree (compact_nickname);


--
-- Name: marketplace_card_ocr_leftover_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_ocr_leftover_idx ON public.marketplace_card_ocr USING btree (leftover_id);


--
-- Name: marketplace_card_url_hash4_lookup_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_url_hash4_lookup_idx ON public.marketplace_card_url_hash4 USING btree (card_id, hash4);


--
-- Name: marketplace_card_urls_canonical_path_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_urls_canonical_path_idx ON public.marketplace_card_urls USING btree (canonical_path);


--
-- Name: marketplace_card_urls_canonical_path_normalized_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_urls_canonical_path_normalized_idx ON public.marketplace_card_urls USING btree (canonical_path_normalized);


--
-- Name: marketplace_card_urls_ct_id_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_urls_ct_id_idx ON public.marketplace_card_urls USING btree (ct_id);


--
-- Name: marketplace_card_urls_language_slug_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_urls_language_slug_idx ON public.marketplace_card_urls USING btree (language, canonical_slug);


--
-- Name: marketplace_card_urls_language_slug_normalized_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_urls_language_slug_normalized_idx ON public.marketplace_card_urls USING btree (language, canonical_slug_normalized);


--
-- Name: marketplace_card_urls_public_number_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX marketplace_card_urls_public_number_idx ON public.marketplace_card_urls USING btree (public_number);


--
-- Name: marketplace_card_urls_unique_canonical_path_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX marketplace_card_urls_unique_canonical_path_idx ON public.marketplace_card_urls USING btree (canonical_path) WHERE is_unique;


--
-- Name: marketplace_card_urls_unique_canonical_path_normalized_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX marketplace_card_urls_unique_canonical_path_normalized_idx ON public.marketplace_card_urls USING btree (canonical_path_normalized) WHERE is_unique;


--
-- Name: marketplace_card_urls_uniqueness_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_urls_uniqueness_idx ON public.marketplace_card_urls USING btree (is_unique, duplicate_group_size DESC, language, canonical_slug_normalized);


--
-- Name: marketplace_card_variations_variation_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_variations_variation_idx ON public.marketplace_card_variations USING btree (variation_key, card_id);


--
-- Name: marketplace_card_versions_blueprint_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_versions_blueprint_idx ON public.marketplace_card_versions USING btree (blueprint_id);


--
-- Name: marketplace_card_versions_ct_id_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX marketplace_card_versions_ct_id_key ON public.marketplace_card_versions USING btree (ct_id);


--
-- Name: marketplace_card_versions_expansion_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_versions_expansion_idx ON public.marketplace_card_versions USING btree (expansion_name, expansion_number_int, expansion_number, card_id);


--
-- Name: marketplace_card_watchlist_analytics_count_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_watchlist_analytics_count_idx ON public.marketplace_card_watchlist_analytics USING btree (watchlist_count DESC, updated_at DESC);


--
-- Name: marketplace_card_watchlist_users_user_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_watchlist_users_user_idx ON public.marketplace_card_watchlist_users USING btree (user_uid, updated_at DESC);


--
-- Name: marketplace_card_weights_best_seller_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_weights_best_seller_idx ON public.marketplace_card_weights USING btree (best_seller_score DESC, combined_weight DESC);


--
-- Name: marketplace_card_weights_featured_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_weights_featured_idx ON public.marketplace_card_weights USING btree (featured_score DESC, combined_weight DESC);


--
-- Name: marketplace_card_weights_new_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_weights_new_idx ON public.marketplace_card_weights USING btree (new_7d DESC, combined_weight DESC);


--
-- Name: marketplace_card_weights_popular_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_weights_popular_idx ON public.marketplace_card_weights USING btree (popular_score DESC, listed_qty_now DESC);


--
-- Name: marketplace_card_weights_sold_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_weights_sold_idx ON public.marketplace_card_weights USING btree (sold_7d DESC, combined_weight DESC);


--
-- Name: marketplace_card_weights_weight_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_card_weights_weight_idx ON public.marketplace_card_weights USING btree (combined_weight DESC, card_id DESC);


--
-- Name: marketplace_cards_imported_at_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_cards_imported_at_idx ON public.marketplace_cards USING btree (imported_at DESC NULLS LAST);


--
-- Name: marketplace_cards_item_kind_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_cards_item_kind_idx ON public.marketplace_cards USING btree (item_kind, product_type, imported_at DESC NULLS LAST);


--
-- Name: marketplace_cards_name_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_cards_name_idx ON public.marketplace_cards USING btree (name);


--
-- Name: marketplace_cards_name_trgm_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_cards_name_trgm_idx ON public.marketplace_cards USING gin (name public.gin_trgm_ops);


--
-- Name: marketplace_cardtrader_1dr_assets_seller_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_cardtrader_1dr_assets_seller_idx ON public.marketplace_cardtrader_1dr_assets USING btree (seller_uid, price_pkn DESC);


--
-- Name: marketplace_cardtrader_import_jobs_game_recent_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_cardtrader_import_jobs_game_recent_idx ON public.marketplace_cardtrader_import_jobs USING btree (lower(game), requested_at DESC);


--
-- Name: marketplace_cardtrader_import_jobs_one_active_game_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX marketplace_cardtrader_import_jobs_one_active_game_idx ON public.marketplace_cardtrader_import_jobs USING btree (lower(game)) WHERE (status = ANY (ARRAY['queued'::text, 'running'::text]));


--
-- Name: marketplace_cardtrader_import_jobs_status_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_cardtrader_import_jobs_status_idx ON public.marketplace_cardtrader_import_jobs USING btree (status, requested_at DESC);


--
-- Name: marketplace_cardtrader_product_links_listing_uidx; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX marketplace_cardtrader_product_links_listing_uidx ON public.marketplace_cardtrader_product_links USING btree (listing_id);


--
-- Name: marketplace_cardtrader_product_links_seller_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_cardtrader_product_links_seller_idx ON public.marketplace_cardtrader_product_links USING btree (seller_uid, last_seen_at DESC);


--
-- Name: marketplace_checkout_holds_listing_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_checkout_holds_listing_idx ON public.marketplace_checkout_holds USING btree (listing_id);


--
-- Name: marketplace_cm_expansion_rules_lookup_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_cm_expansion_rules_lookup_idx ON public.marketplace_cm_expansion_rules USING btree (expansion_name, cardmarket_locale, confidence);


--
-- Name: marketplace_cm_expansion_rules_slug_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_cm_expansion_rules_slug_idx ON public.marketplace_cm_expansion_rules USING btree (cardmarket_expansion_slug, cardmarket_locale);


--
-- Name: marketplace_cm_product_parsing_expansion_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_cm_product_parsing_expansion_idx ON public.marketplace_cm_product_parsing USING btree (expansion_name, cardmarket_locale, match_status);


--
-- Name: marketplace_cm_product_parsing_slug_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_cm_product_parsing_slug_idx ON public.marketplace_cm_product_parsing USING btree (cardmarket_product_slug, cardmarket_locale);


--
-- Name: marketplace_cm_product_parsing_url_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX marketplace_cm_product_parsing_url_idx ON public.marketplace_cm_product_parsing USING btree (cardmarket_url);


--
-- Name: marketplace_cm_refinement_log_blueprint_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_cm_refinement_log_blueprint_idx ON public.marketplace_cm_refinement_log USING btree (blueprint_id, status, created_at DESC);


--
-- Name: marketplace_cm_refinement_log_status_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_cm_refinement_log_status_idx ON public.marketplace_cm_refinement_log USING btree (status, created_at DESC);


--
-- Name: marketplace_cm_scrape_observations_blueprint_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_cm_scrape_observations_blueprint_idx ON public.marketplace_cm_scrape_observations USING btree (matched_blueprint_id, observed_at DESC);


--
-- Name: marketplace_cm_scrape_observations_status_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_cm_scrape_observations_status_idx ON public.marketplace_cm_scrape_observations USING btree (status, observed_at DESC);


--
-- Name: marketplace_cm_scrape_observations_url_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX marketplace_cm_scrape_observations_url_idx ON public.marketplace_cm_scrape_observations USING btree (cardmarket_url);


--
-- Name: marketplace_cm_verified_links_expansion_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_cm_verified_links_expansion_idx ON public.marketplace_cm_verified_links USING btree (expansion_name, cardmarket_locale, verified_at DESC);


--
-- Name: marketplace_cm_verified_links_url_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX marketplace_cm_verified_links_url_idx ON public.marketplace_cm_verified_links USING btree (cardmarket_url);


--
-- Name: marketplace_expansion_aliases_compact_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_expansion_aliases_compact_idx ON public.marketplace_expansion_aliases USING btree (compact_alias, priority, normalized_expansion_name);


--
-- Name: marketplace_expansion_aliases_expansion_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_expansion_aliases_expansion_idx ON public.marketplace_expansion_aliases USING btree (normalized_expansion_name, priority);


--
-- Name: marketplace_expansion_numbers_compact_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_expansion_numbers_compact_idx ON public.marketplace_expansion_numbers USING btree (compact_number);


--
-- Name: marketplace_hot_blueprints_score_1h_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_hot_blueprints_score_1h_idx ON public.marketplace_hot_blueprints USING btree (hot_score_1h DESC, last_event_at DESC NULLS LAST);


--
-- Name: marketplace_hot_blueprints_score_24h_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_hot_blueprints_score_24h_idx ON public.marketplace_hot_blueprints USING btree (hot_score_24h DESC, last_event_at DESC NULLS LAST);


--
-- Name: marketplace_leftover_art_layouts_version_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_leftover_art_layouts_version_idx ON public.marketplace_leftover_art_layouts USING btree (version);


--
-- Name: marketplace_leftover_art_shades_sampled_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_leftover_art_shades_sampled_idx ON public.marketplace_leftover_art_shades USING btree (sampled_at DESC);


--
-- Name: marketplace_listing_stats_daily_day_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_listing_stats_daily_day_idx ON public.marketplace_listing_stats_daily USING btree (observed_day DESC, source);


--
-- Name: marketplace_listing_stats_daily_sold_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_listing_stats_daily_sold_idx ON public.marketplace_listing_stats_daily USING btree (card_id, observed_day DESC);


--
-- Name: marketplace_name_ngrams_card_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_name_ngrams_card_idx ON public.marketplace_name_ngrams USING btree (card_id, language);


--
-- Name: marketplace_name_ngrams_chunk_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_name_ngrams_chunk_idx ON public.marketplace_name_ngrams USING btree (language, chunk, is_prefix, source_weight DESC, card_id);


--
-- Name: marketplace_outbox_pending_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_outbox_pending_idx ON public.marketplace_outbox USING btree (available_at, id) WHERE (processed_at IS NULL);


--
-- Name: marketplace_outbox_pending_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX marketplace_outbox_pending_key ON public.marketplace_outbox USING btree (idempotency_key) WHERE ((processed_at IS NULL) AND (idempotency_key IS NOT NULL));


--
-- Name: marketplace_price_observations_blueprint_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_price_observations_blueprint_idx ON public.marketplace_price_observations USING btree (blueprint_id, observed_at DESC);


--
-- Name: marketplace_price_observations_dimensions_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_price_observations_dimensions_idx ON public.marketplace_price_observations USING btree (blueprint_id, source, condition, language, reverse, first_edition, foil_state, sealed, signed, graded, grading_company, grade, observed_at DESC);


--
-- Name: marketplace_price_observations_source_item_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_price_observations_source_item_idx ON public.marketplace_price_observations USING btree (source_item_id);


--
-- Name: marketplace_query_chunk_events_hot_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_query_chunk_events_hot_idx ON public.marketplace_query_chunk_events USING btree (language, event_type, total_weight DESC, last_seen_at DESC);


--
-- Name: marketplace_safe_items_owner_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_safe_items_owner_idx ON public.marketplace_safe_items USING btree (owner_uid, updated_at DESC);


--
-- Name: marketplace_safe_items_scan_item_uidx; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX marketplace_safe_items_scan_item_uidx ON public.marketplace_safe_items USING btree (source_scan_item_id) WHERE (source_scan_item_id IS NOT NULL);


--
-- Name: marketplace_search_candidates_expansion_name_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_search_candidates_expansion_name_idx ON public.marketplace_search_candidates USING btree (expansion_name, search_weight DESC);


--
-- Name: marketplace_search_candidates_name_prefix_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_search_candidates_name_prefix_idx ON public.marketplace_search_candidates USING btree (name_prefix, search_weight DESC, imported_at DESC NULLS LAST);


--
-- Name: marketplace_search_candidates_name_set_card_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_search_candidates_name_set_card_id ON public.marketplace_search_candidates USING btree (name, set_name, card_id DESC) WHERE ((item_kind = 'single'::text) AND (product_type = 'card'::text));


--
-- Name: marketplace_search_candidates_pokedex_sort_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_search_candidates_pokedex_sort_idx ON public.marketplace_search_candidates USING btree (pokedex_sort, version, expansion_sort, collector_sort, card_id);


--
-- Name: marketplace_search_candidates_search_text_trgm_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_search_candidates_search_text_trgm_idx ON public.marketplace_search_candidates USING gin (search_text public.gin_trgm_ops);


--
-- Name: marketplace_search_candidates_set_order_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_search_candidates_set_order_idx ON public.marketplace_search_candidates USING btree (set_name, set_order);


--
-- Name: marketplace_search_candidates_set_prefix_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_search_candidates_set_prefix_idx ON public.marketplace_search_candidates USING btree (set_prefix, search_weight DESC, imported_at DESC NULLS LAST);


--
-- Name: marketplace_search_candidates_set_singles_card_id; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_search_candidates_set_singles_card_id ON public.marketplace_search_candidates USING btree (set_name, card_id DESC) WHERE ((item_kind = 'single'::text) AND (product_type = 'card'::text));


--
-- Name: marketplace_search_candidates_version_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_search_candidates_version_idx ON public.marketplace_search_candidates USING btree (version);


--
-- Name: marketplace_seller_books_username_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_seller_books_username_idx ON public.marketplace_seller_books USING btree (game, username);


--
-- Name: marketplace_set_card_counts_slug_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_set_card_counts_slug_idx ON public.marketplace_set_card_counts USING btree (slug);


--
-- Name: marketplace_tile_quote_buys_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_tile_quote_buys_idx ON public.marketplace_buy_orders USING btree (card_id, price_pkn DESC) WHERE (status = 'open'::text);


--
-- Name: marketplace_user_carts_card_ids_gin; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_user_carts_card_ids_gin ON public.marketplace_user_carts USING gin (card_ids);


--
-- Name: marketplace_user_carts_updated_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_user_carts_updated_idx ON public.marketplace_user_carts USING btree (updated_at DESC);


--
-- Name: marketplace_user_listing_events_card_day_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_user_listing_events_card_day_idx ON public.marketplace_user_listing_events USING btree (card_id, occurred_at DESC);


--
-- Name: marketplace_user_listing_events_type_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_user_listing_events_type_idx ON public.marketplace_user_listing_events USING btree (event_type, occurred_at DESC);


--
-- Name: marketplace_user_listings_active_card_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_user_listings_active_card_idx ON public.marketplace_user_listings USING btree (card_id, status, price_pkn, created_at DESC);


--
-- Name: marketplace_user_listings_ct_import_uidx; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX marketplace_user_listings_ct_import_uidx ON public.marketplace_user_listings USING btree (seller_uid, source_listing_id) WHERE ((source = 'cardtrader_seller_import'::text) AND (source_listing_id ~~ 'ct:%'::text) AND (status = ANY (ARRAY['active'::text, 'paused'::text, 'sold_out'::text])));


--
-- Name: marketplace_user_listings_ct_product_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_user_listings_ct_product_idx ON public.marketplace_user_listings USING btree (seller_uid, source_listing_id) WHERE ((source_listing_id ~~ 'ct:%'::text) AND (source_listing_id <> ''::text));


--
-- Name: marketplace_user_listings_homepage_native_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_user_listings_homepage_native_idx ON public.marketplace_user_listings USING btree (card_id, price_pkn, updated_at DESC) WHERE ((status = 'active'::text) AND (quantity_available > 0) AND (price_pkn > (0)::numeric) AND (shipping_available = true));


--
-- Name: marketplace_user_listings_price_dimensions_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_user_listings_price_dimensions_idx ON public.marketplace_user_listings USING btree (card_id, status, condition, language, reverse, first_edition, foil_state, sealed, signed, graded, grading_company, grade, price_pkn);


--
-- Name: marketplace_user_listings_scan_row_uidx; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX marketplace_user_listings_scan_row_uidx ON public.marketplace_user_listings USING btree (source_listing_id) WHERE ((source = 'pokoin_scan_batch'::text) AND (source_listing_id <> ''::text) AND (source_listing_id !~~ 'ct:%'::text));


--
-- Name: marketplace_user_listings_seller_game_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_user_listings_seller_game_idx ON public.marketplace_user_listings USING btree (seller_uid, marketplace_game, status);


--
-- Name: marketplace_user_listings_seller_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_user_listings_seller_idx ON public.marketplace_user_listings USING btree (seller_uid, updated_at DESC);


--
-- Name: marketplace_user_listings_status_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_user_listings_status_idx ON public.marketplace_user_listings USING btree (status, updated_at DESC);


--
-- Name: marketplace_user_recents_game_updated_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_user_recents_game_updated_idx ON public.marketplace_user_recents USING btree (game, updated_at DESC);


--
-- Name: marketplace_user_recents_updated_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_user_recents_updated_idx ON public.marketplace_user_recents USING btree (updated_at DESC);


--
-- Name: marketplace_ux_events_occurred_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_ux_events_occurred_idx ON public.marketplace_ux_events USING btree (occurred_at);


--
-- Name: marketplace_ux_events_visitor_occurred_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_ux_events_visitor_occurred_idx ON public.marketplace_ux_events USING btree (visitor_id, occurred_at);


--
-- Name: marketplace_variations_compact_aliases_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX marketplace_variations_compact_aliases_idx ON public.marketplace_variations USING gin (compact_aliases);


--
-- Name: news_events_article_time_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX news_events_article_time_idx ON public.news_events USING btree (article_id, created_at);


--
-- Name: news_events_time_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX news_events_time_idx ON public.news_events USING btree (created_at);


--
-- Name: poko_discord_links_unlinked_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX poko_discord_links_unlinked_idx ON public.poko_discord_links USING btree (unlinked_at) WHERE (unlinked_at IS NULL);


--
-- Name: poko_telegram_link_codes_uid_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX poko_telegram_link_codes_uid_idx ON public.poko_telegram_link_codes USING btree (firebase_uid);


--
-- Name: poko_telegram_links_unlinked_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX poko_telegram_links_unlinked_idx ON public.poko_telegram_links USING btree (unlinked_at) WHERE (unlinked_at IS NULL);


--
-- Name: poko_user_personal_snapshot_updated_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX poko_user_personal_snapshot_updated_idx ON public.poko_user_personal_snapshot USING btree (updated_at DESC);


--
-- Name: pokoin_pokemon_blueprints_expansion_id_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX pokoin_pokemon_blueprints_expansion_id_idx ON public.pokoin_pokemon_blueprints USING btree (expansion_id);


--
-- Name: pokoin_pokemon_blueprints_name_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX pokoin_pokemon_blueprints_name_idx ON public.pokoin_pokemon_blueprints USING btree (name);


--
-- Name: pokoin_pokemon_blueprints_name_trgm_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX pokoin_pokemon_blueprints_name_trgm_idx ON public.pokoin_pokemon_blueprints USING gin (name public.gin_trgm_ops);


--
-- Name: pokoin_pokemon_expansions_compact_trgm_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX pokoin_pokemon_expansions_compact_trgm_idx ON public.pokoin_pokemon_expansions USING gin (compact_name public.gin_trgm_ops);


--
-- Name: pokoin_pokemon_expansions_expansion_id_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX pokoin_pokemon_expansions_expansion_id_idx ON public.pokoin_pokemon_expansions USING btree (expansion_id);


--
-- Name: pokoin_pokemon_expansions_expansion_id_uidx; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX pokoin_pokemon_expansions_expansion_id_uidx ON public.pokoin_pokemon_expansions USING btree (expansion_id) WHERE (expansion_id IS NOT NULL);


--
-- Name: pokoin_pokemon_expansions_nationality_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX pokoin_pokemon_expansions_nationality_idx ON public.pokoin_pokemon_expansions USING btree (nationality, milo_gallery);


--
-- Name: pokoin_pokemon_expansions_normalized_trgm_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX pokoin_pokemon_expansions_normalized_trgm_idx ON public.pokoin_pokemon_expansions USING gin (normalized_name public.gin_trgm_ops);


--
-- Name: rarity_languages_language_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX rarity_languages_language_idx ON public.rarity_languages USING btree (language, localized_name);


--
-- Name: scan_batches_seller_open_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX scan_batches_seller_open_idx ON public.scan_batches USING btree (seller_uid, status, updated_at DESC);


--
-- Name: scan_items_batch_position_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX scan_items_batch_position_idx ON public.scan_items USING btree (batch_id, "position");


--
-- Name: scan_items_batch_seq_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX scan_items_batch_seq_idx ON public.scan_items USING btree (batch_id, seq);


--
-- Name: scan_pairings_expires_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX scan_pairings_expires_idx ON public.scan_pairings USING btree (expires_at);


--
-- Name: scan_rate_limits_window_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX scan_rate_limits_window_idx ON public.scan_rate_limits USING btree (window_start);


--
-- Name: scan_sessions_batch_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX scan_sessions_batch_idx ON public.scan_sessions USING btree (batch_id, created_at DESC);


--
-- Name: scan_sessions_seller_live_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX scan_sessions_seller_live_idx ON public.scan_sessions USING btree (seller_uid, status) WHERE (status <> 'ended'::text);


--
-- Name: seller_api_events_created_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX seller_api_events_created_idx ON public.seller_api_events USING btree (created_at);


--
-- Name: seller_api_events_event_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX seller_api_events_event_key ON public.seller_api_events USING btree (seller_uid, event_id);


--
-- Name: seller_api_events_seller_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX seller_api_events_seller_idx ON public.seller_api_events USING btree (seller_uid, id);


--
-- Name: seller_api_events_seller_tx_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX seller_api_events_seller_tx_idx ON public.seller_api_events USING btree (seller_uid, transaction, id);


--
-- Name: seller_api_grants_seller_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX seller_api_grants_seller_idx ON public.seller_api_grants USING btree (seller_uid) WHERE (revoked_at IS NULL);


--
-- Name: seller_api_grants_token_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX seller_api_grants_token_key ON public.seller_api_grants USING btree (token_hash);


--
-- Name: seller_api_listing_keys_listing_uidx; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX seller_api_listing_keys_listing_uidx ON public.seller_api_listing_keys USING btree (grant_id, listing_id) WHERE (listing_id IS NOT NULL);


--
-- Name: seller_channel_devices_grant_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX seller_channel_devices_grant_idx ON public.seller_channel_devices USING btree (grant_id) WHERE (revoked_at IS NULL);


--
-- Name: seller_channel_devices_live_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX seller_channel_devices_live_key ON public.seller_channel_devices USING btree (seller_uid, channel) WHERE (revoked_at IS NULL);


--
-- Name: seller_pricing_group_members_group_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX seller_pricing_group_members_group_idx ON public.seller_pricing_group_members USING btree (group_id);


--
-- Name: seller_pricing_group_members_seller_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX seller_pricing_group_members_seller_idx ON public.seller_pricing_group_members USING btree (seller_uid);


--
-- Name: seller_pricing_groups_daily_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX seller_pricing_groups_daily_idx ON public.seller_pricing_groups USING btree (seller_uid) WHERE auto_daily;


--
-- Name: seller_pricing_groups_name_uidx; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX seller_pricing_groups_name_uidx ON public.seller_pricing_groups USING btree (seller_uid, lower(name));


--
-- Name: seller_webhook_deliveries_event_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX seller_webhook_deliveries_event_idx ON public.seller_webhook_deliveries USING btree (event_pk);


--
-- Name: seller_webhook_deliveries_event_key; Type: INDEX; Schema: public; Owner: -
--

CREATE UNIQUE INDEX seller_webhook_deliveries_event_key ON public.seller_webhook_deliveries USING btree (grant_id, event_pk);


--
-- Name: seller_webhook_deliveries_grant_open_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX seller_webhook_deliveries_grant_open_idx ON public.seller_webhook_deliveries USING btree (grant_id, event_pk) WHERE (delivered_at IS NULL);


--
-- Name: seller_webhook_deliveries_pending_grant_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX seller_webhook_deliveries_pending_grant_idx ON public.seller_webhook_deliveries USING btree (grant_id, rank, available_at, id) WHERE ((delivered_at IS NULL) AND (attempts < 8));


--
-- Name: seller_webhook_deliveries_pending_idx; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX seller_webhook_deliveries_pending_idx ON public.seller_webhook_deliveries USING btree (available_at, id) WHERE (delivered_at IS NULL);


--
-- Name: marketplace_blueprint_artists marketplace_blueprint_artists_copy_same_art; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER marketplace_blueprint_artists_copy_same_art AFTER INSERT ON public.marketplace_blueprint_artists FOR EACH ROW EXECUTE FUNCTION public.marketplace_blueprint_artists_copy_same_art();


--
-- Name: marketplace_blueprint_artists marketplace_blueprint_artists_sync_candidate; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER marketplace_blueprint_artists_sync_candidate AFTER INSERT OR DELETE OR UPDATE OF artist, illustrator ON public.marketplace_blueprint_artists FOR EACH ROW EXECUTE FUNCTION public.marketplace_candidates_sync_artist();


--
-- Name: marketplace_cards marketplace_cards_resolve_printed_number; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER marketplace_cards_resolve_printed_number BEFORE INSERT OR UPDATE OF card_number, cdn_image_url, image_url, preview_image_url, ct_id, product_type ON public.marketplace_cards FOR EACH ROW EXECUTE FUNCTION public.marketplace_cards_resolve_printed_number();


--
-- Name: marketplace_cards marketplace_cards_resolve_printed_rarity; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER marketplace_cards_resolve_printed_rarity BEFORE INSERT OR UPDATE OF card_number, ct_id, product_type ON public.marketplace_cards FOR EACH ROW EXECUTE FUNCTION public.marketplace_cards_resolve_printed_rarity();


--
-- Name: marketplace_cards marketplace_cards_sanitize_tag_team_name; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER marketplace_cards_sanitize_tag_team_name BEFORE INSERT OR UPDATE OF name, product_type ON public.marketplace_cards FOR EACH ROW EXECUTE FUNCTION public.marketplace_cards_sanitize_tag_team_name();


--
-- Name: marketplace_cards marketplace_cards_set_rarity_kind; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER marketplace_cards_set_rarity_kind BEFORE INSERT OR UPDATE OF rarity, card_number ON public.marketplace_cards FOR EACH ROW EXECUTE FUNCTION public.marketplace_cards_set_rarity_kind();


--
-- Name: marketplace_cardtrader_product_links marketplace_cardtrader_product_links_bump_del; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER marketplace_cardtrader_product_links_bump_del AFTER DELETE ON public.marketplace_cardtrader_product_links REFERENCING OLD TABLE AS old_rows FOR EACH STATEMENT EXECUTE FUNCTION public.marketplace_listing_link_bump();


--
-- Name: marketplace_cardtrader_product_links marketplace_cardtrader_product_links_bump_ins; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER marketplace_cardtrader_product_links_bump_ins AFTER INSERT ON public.marketplace_cardtrader_product_links REFERENCING NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION public.marketplace_listing_link_bump();


--
-- Name: marketplace_cardtrader_product_links marketplace_cardtrader_product_links_bump_upd; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER marketplace_cardtrader_product_links_bump_upd AFTER UPDATE ON public.marketplace_cardtrader_product_links REFERENCING OLD TABLE AS old_rows NEW TABLE AS new_rows FOR EACH STATEMENT EXECUTE FUNCTION public.marketplace_listing_link_bump();


--
-- Name: marketplace_search_candidates marketplace_search_candidates_apply_search_labels; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER marketplace_search_candidates_apply_search_labels BEFORE INSERT OR UPDATE OF search_text, rarity, card_number, product_variant, item_kind ON public.marketplace_search_candidates FOR EACH ROW EXECUTE FUNCTION public.marketplace_search_candidates_apply_search_labels();


--
-- Name: marketplace_search_candidates marketplace_search_candidates_copy_same_art_artist; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER marketplace_search_candidates_copy_same_art_artist AFTER INSERT OR DELETE OR UPDATE OF version ON public.marketplace_search_candidates FOR EACH ROW EXECUTE FUNCTION public.marketplace_search_candidates_copy_same_art_artist();


--
-- Name: marketplace_search_candidates marketplace_search_candidates_pokedex_sort_ins; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER marketplace_search_candidates_pokedex_sort_ins AFTER INSERT ON public.marketplace_search_candidates REFERENCING NEW TABLE AS new_table FOR EACH STATEMENT EXECUTE FUNCTION public.marketplace_candidates_pokedex_sort_after_insert();


--
-- Name: marketplace_search_candidates marketplace_search_candidates_pokedex_sort_upd; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER marketplace_search_candidates_pokedex_sort_upd AFTER UPDATE ON public.marketplace_search_candidates REFERENCING OLD TABLE AS old_table NEW TABLE AS new_table FOR EACH STATEMENT EXECUTE FUNCTION public.marketplace_candidates_pokedex_sort_after_update();


--
-- Name: marketplace_search_candidates marketplace_search_candidates_pull_artist; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER marketplace_search_candidates_pull_artist BEFORE INSERT ON public.marketplace_search_candidates FOR EACH ROW EXECUTE FUNCTION public.marketplace_candidates_pull_artist();


--
-- Name: marketplace_search_candidates marketplace_search_candidates_pull_pokedex_sort; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER marketplace_search_candidates_pull_pokedex_sort BEFORE INSERT OR UPDATE OF name, expansion_name ON public.marketplace_search_candidates FOR EACH ROW EXECUTE FUNCTION public.marketplace_candidates_pull_pokedex_sort();


--
-- Name: marketplace_search_candidates marketplace_search_candidates_set_rarity_kind; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER marketplace_search_candidates_set_rarity_kind BEFORE INSERT OR UPDATE OF rarity, card_number ON public.marketplace_search_candidates FOR EACH ROW EXECUTE FUNCTION public.marketplace_cards_set_rarity_kind();


--
-- Name: marketplace_user_listings marketplace_user_listings_audit_trg; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER marketplace_user_listings_audit_trg AFTER INSERT OR DELETE OR UPDATE ON public.marketplace_user_listings FOR EACH ROW EXECUTE FUNCTION public.marketplace_user_listings_audit();


--
-- Name: marketplace_user_listings marketplace_user_listings_ct_identity_trg; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER marketplace_user_listings_ct_identity_trg BEFORE INSERT OR UPDATE OF source_listing_id, source, status, seller_uid ON public.marketplace_user_listings FOR EACH ROW EXECUTE FUNCTION public.marketplace_listing_ct_identity_guard();


--
-- Name: marketplace_user_listings marketplace_user_listings_event_trg; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER marketplace_user_listings_event_trg AFTER INSERT OR DELETE OR UPDATE ON public.marketplace_user_listings FOR EACH ROW EXECUTE FUNCTION public.marketplace_listing_event_log();


--
-- Name: marketplace_user_listings marketplace_user_listings_revision_trg; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER marketplace_user_listings_revision_trg BEFORE INSERT OR UPDATE ON public.marketplace_user_listings FOR EACH ROW EXECUTE FUNCTION public.marketplace_listing_revision_bump();


--
-- Name: scan_items scan_items_guard_event; Type: TRIGGER; Schema: public; Owner: -
--

CREATE TRIGGER scan_items_guard_event BEFORE UPDATE ON public.scan_items FOR EACH ROW EXECUTE FUNCTION public.scan_items_guard_event();


--
-- Name: current current_snapshot_id_fkey; Type: FK CONSTRAINT; Schema: cm_prices; Owner: -
--

ALTER TABLE ONLY cm_prices.current
    ADD CONSTRAINT current_snapshot_id_fkey FOREIGN KEY (snapshot_id) REFERENCES cm_prices.snapshots(id);


--
-- Name: cardtrader_blueprint_daily_analytics cardtrader_blueprint_daily_analytics_blueprint_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.cardtrader_blueprint_daily_analytics
    ADD CONSTRAINT cardtrader_blueprint_daily_analytics_blueprint_id_fkey FOREIGN KEY (blueprint_id) REFERENCES public.pokoin_pokemon_blueprints(id) ON DELETE CASCADE;


--
-- Name: cardtrader_zero_picks cardtrader_zero_picks_undo_of_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.cardtrader_zero_picks
    ADD CONSTRAINT cardtrader_zero_picks_undo_of_fkey FOREIGN KEY (undo_of) REFERENCES public.cardtrader_zero_picks(id);


--
-- Name: limitless_marketplace_expansion_blueprints limitless_marketplace_expansion_blueprints_blueprint_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.limitless_marketplace_expansion_blueprints
    ADD CONSTRAINT limitless_marketplace_expansion_blueprints_blueprint_id_fkey FOREIGN KEY (blueprint_id) REFERENCES public.pokoin_pokemon_blueprints(id) ON DELETE CASCADE;


--
-- Name: limitless_marketplace_expansion_blueprints limitless_marketplace_expansion_blueprints_expansion_key_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.limitless_marketplace_expansion_blueprints
    ADD CONSTRAINT limitless_marketplace_expansion_blueprints_expansion_key_fkey FOREIGN KEY (expansion_key) REFERENCES public.limitless_marketplace_expansions(expansion_key) ON DELETE CASCADE;


--
-- Name: limitless_public_deck_core_cards limitless_public_deck_core_cards_deck_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.limitless_public_deck_core_cards
    ADD CONSTRAINT limitless_public_deck_core_cards_deck_id_fkey FOREIGN KEY (deck_id) REFERENCES public.limitless_public_decks(deck_id) ON DELETE CASCADE;


--
-- Name: limitless_public_deck_players limitless_public_deck_players_deck_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.limitless_public_deck_players
    ADD CONSTRAINT limitless_public_deck_players_deck_id_fkey FOREIGN KEY (deck_id) REFERENCES public.limitless_public_decks(deck_id) ON DELETE CASCADE;


--
-- Name: limitless_public_deck_results limitless_public_deck_results_deck_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.limitless_public_deck_results
    ADD CONSTRAINT limitless_public_deck_results_deck_id_fkey FOREIGN KEY (deck_id) REFERENCES public.limitless_public_decks(deck_id) ON DELETE CASCADE;


--
-- Name: limitless_public_tournament_standings limitless_public_tournament_standings_tournament_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.limitless_public_tournament_standings
    ADD CONSTRAINT limitless_public_tournament_standings_tournament_id_fkey FOREIGN KEY (tournament_id) REFERENCES public.limitless_public_tournaments(tournament_id) ON DELETE CASCADE;


--
-- Name: marketplace_artist_debug_skips marketplace_artist_debug_skips_blueprint_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_artist_debug_skips
    ADD CONSTRAINT marketplace_artist_debug_skips_blueprint_id_fkey FOREIGN KEY (blueprint_id) REFERENCES public.pokoin_pokemon_blueprints(id) ON DELETE CASCADE;


--
-- Name: marketplace_blueprint_artists marketplace_blueprint_artists_blueprint_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_blueprint_artists
    ADD CONSTRAINT marketplace_blueprint_artists_blueprint_id_fkey FOREIGN KEY (blueprint_id) REFERENCES public.pokoin_pokemon_blueprints(id) ON DELETE CASCADE;


--
-- Name: marketplace_blueprint_classification_overrides marketplace_blueprint_classification_override_blueprint_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_blueprint_classification_overrides
    ADD CONSTRAINT marketplace_blueprint_classification_override_blueprint_id_fkey FOREIGN KEY (blueprint_id) REFERENCES public.pokoin_pokemon_blueprints(id) ON DELETE CASCADE;


--
-- Name: marketplace_blueprint_tcg_metadata marketplace_blueprint_tcg_metadata_blueprint_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_blueprint_tcg_metadata
    ADD CONSTRAINT marketplace_blueprint_tcg_metadata_blueprint_id_fkey FOREIGN KEY (blueprint_id) REFERENCES public.pokoin_pokemon_blueprints(id) ON DELETE CASCADE;


--
-- Name: marketplace_buy_order_fills marketplace_buy_order_fills_buy_order_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_buy_order_fills
    ADD CONSTRAINT marketplace_buy_order_fills_buy_order_id_fkey FOREIGN KEY (buy_order_id) REFERENCES public.marketplace_buy_orders(id);


--
-- Name: marketplace_card_cart_analytics marketplace_card_cart_analytics_blueprint_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_cart_analytics
    ADD CONSTRAINT marketplace_card_cart_analytics_blueprint_id_fkey FOREIGN KEY (blueprint_id) REFERENCES public.pokoin_pokemon_blueprints(id) ON DELETE CASCADE;


--
-- Name: marketplace_card_cart_users marketplace_card_cart_users_blueprint_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_cart_users
    ADD CONSTRAINT marketplace_card_cart_users_blueprint_id_fkey FOREIGN KEY (blueprint_id) REFERENCES public.pokoin_pokemon_blueprints(id) ON DELETE CASCADE;


--
-- Name: marketplace_card_name_translations marketplace_card_name_translations_name_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_name_translations
    ADD CONSTRAINT marketplace_card_name_translations_name_fkey FOREIGN KEY (name) REFERENCES public.marketplace_card_names(name) ON DELETE CASCADE;


--
-- Name: marketplace_card_nickname_hits marketplace_card_nickname_hits_card_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_nickname_hits
    ADD CONSTRAINT marketplace_card_nickname_hits_card_id_fkey FOREIGN KEY (card_id) REFERENCES public.marketplace_search_candidates(card_id) ON DELETE CASCADE;


--
-- Name: marketplace_card_pipeline_notes marketplace_card_pipeline_notes_blueprint_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_pipeline_notes
    ADD CONSTRAINT marketplace_card_pipeline_notes_blueprint_id_fkey FOREIGN KEY (blueprint_id) REFERENCES public.pokoin_pokemon_blueprints(id) ON DELETE CASCADE;


--
-- Name: marketplace_card_url_hash4 marketplace_card_url_hash4_card_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_url_hash4
    ADD CONSTRAINT marketplace_card_url_hash4_card_id_fkey FOREIGN KEY (card_id) REFERENCES public.marketplace_search_candidates(card_id) ON UPDATE CASCADE ON DELETE CASCADE;


--
-- Name: marketplace_card_urls marketplace_card_urls_card_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_urls
    ADD CONSTRAINT marketplace_card_urls_card_id_fkey FOREIGN KEY (card_id) REFERENCES public.marketplace_search_candidates(card_id) ON UPDATE CASCADE ON DELETE CASCADE;


--
-- Name: marketplace_card_variations marketplace_card_variations_card_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_variations
    ADD CONSTRAINT marketplace_card_variations_card_id_fkey FOREIGN KEY (card_id) REFERENCES public.marketplace_search_candidates(card_id) ON UPDATE CASCADE ON DELETE CASCADE;


--
-- Name: marketplace_card_variations marketplace_card_variations_variation_key_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_variations
    ADD CONSTRAINT marketplace_card_variations_variation_key_fkey FOREIGN KEY (variation_key) REFERENCES public.marketplace_variations(variation_key) ON DELETE CASCADE;


--
-- Name: marketplace_card_watchlist_analytics marketplace_card_watchlist_analytics_blueprint_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_watchlist_analytics
    ADD CONSTRAINT marketplace_card_watchlist_analytics_blueprint_id_fkey FOREIGN KEY (blueprint_id) REFERENCES public.pokoin_pokemon_blueprints(id) ON DELETE CASCADE;


--
-- Name: marketplace_card_watchlist_users marketplace_card_watchlist_users_blueprint_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_card_watchlist_users
    ADD CONSTRAINT marketplace_card_watchlist_users_blueprint_id_fkey FOREIGN KEY (blueprint_id) REFERENCES public.pokoin_pokemon_blueprints(id) ON DELETE CASCADE;


--
-- Name: marketplace_cards marketplace_cards_ct_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_cards
    ADD CONSTRAINT marketplace_cards_ct_id_fkey FOREIGN KEY (ct_id) REFERENCES public.pokoin_pokemon_blueprints(id) ON DELETE CASCADE;


--
-- Name: marketplace_cm_product_parsing marketplace_cm_product_parsing_blueprint_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_cm_product_parsing
    ADD CONSTRAINT marketplace_cm_product_parsing_blueprint_id_fkey FOREIGN KEY (blueprint_id) REFERENCES public.pokoin_pokemon_blueprints(id) ON DELETE CASCADE;


--
-- Name: marketplace_cm_refinement_log marketplace_cm_refinement_log_blueprint_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_cm_refinement_log
    ADD CONSTRAINT marketplace_cm_refinement_log_blueprint_id_fkey FOREIGN KEY (blueprint_id) REFERENCES public.pokoin_pokemon_blueprints(id) ON DELETE CASCADE;


--
-- Name: marketplace_cm_scrape_observations marketplace_cm_scrape_observations_matched_blueprint_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_cm_scrape_observations
    ADD CONSTRAINT marketplace_cm_scrape_observations_matched_blueprint_id_fkey FOREIGN KEY (matched_blueprint_id) REFERENCES public.pokoin_pokemon_blueprints(id) ON DELETE SET NULL;


--
-- Name: marketplace_cm_verified_links marketplace_cm_verified_links_blueprint_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_cm_verified_links
    ADD CONSTRAINT marketplace_cm_verified_links_blueprint_id_fkey FOREIGN KEY (blueprint_id) REFERENCES public.pokoin_pokemon_blueprints(id) ON DELETE CASCADE;


--
-- Name: marketplace_hot_blueprints marketplace_hot_blueprints_blueprint_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_hot_blueprints
    ADD CONSTRAINT marketplace_hot_blueprints_blueprint_id_fkey FOREIGN KEY (blueprint_id) REFERENCES public.pokoin_pokemon_blueprints(id) ON DELETE CASCADE;


--
-- Name: marketplace_search_candidates marketplace_search_candidates_version_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_search_candidates
    ADD CONSTRAINT marketplace_search_candidates_version_fkey FOREIGN KEY (version) REFERENCES public.pokoin_version_sets(version);


--
-- Name: marketplace_visual_kind marketplace_visual_kind_ct_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.marketplace_visual_kind
    ADD CONSTRAINT marketplace_visual_kind_ct_id_fkey FOREIGN KEY (ct_id) REFERENCES public.pokoin_pokemon_blueprints(id) ON DELETE CASCADE;


--
-- Name: scan_items scan_items_batch_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.scan_items
    ADD CONSTRAINT scan_items_batch_id_fkey FOREIGN KEY (batch_id) REFERENCES public.scan_batches(id) ON DELETE CASCADE;


--
-- Name: scan_items scan_items_merged_into_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.scan_items
    ADD CONSTRAINT scan_items_merged_into_fkey FOREIGN KEY (merged_into) REFERENCES public.scan_items(id) ON DELETE SET NULL;


--
-- Name: scan_items scan_items_session_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.scan_items
    ADD CONSTRAINT scan_items_session_id_fkey FOREIGN KEY (session_id) REFERENCES public.scan_sessions(id) ON DELETE SET NULL;


--
-- Name: scan_pairings scan_pairings_session_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.scan_pairings
    ADD CONSTRAINT scan_pairings_session_id_fkey FOREIGN KEY (session_id) REFERENCES public.scan_sessions(id) ON DELETE CASCADE;


--
-- Name: scan_sessions scan_sessions_batch_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.scan_sessions
    ADD CONSTRAINT scan_sessions_batch_id_fkey FOREIGN KEY (batch_id) REFERENCES public.scan_batches(id) ON DELETE CASCADE;


--
-- Name: seller_api_listing_keys seller_api_listing_keys_grant_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.seller_api_listing_keys
    ADD CONSTRAINT seller_api_listing_keys_grant_id_fkey FOREIGN KEY (grant_id) REFERENCES public.seller_api_grants(id) ON DELETE CASCADE;


--
-- Name: seller_channel_devices seller_channel_devices_grant_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.seller_channel_devices
    ADD CONSTRAINT seller_channel_devices_grant_id_fkey FOREIGN KEY (grant_id) REFERENCES public.seller_api_grants(id) ON DELETE CASCADE;


--
-- Name: seller_pricing_group_members seller_pricing_group_members_group_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.seller_pricing_group_members
    ADD CONSTRAINT seller_pricing_group_members_group_id_fkey FOREIGN KEY (group_id) REFERENCES public.seller_pricing_groups(id) ON DELETE CASCADE;


--
-- Name: seller_pricing_group_members seller_pricing_group_members_listing_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.seller_pricing_group_members
    ADD CONSTRAINT seller_pricing_group_members_listing_id_fkey FOREIGN KEY (listing_id) REFERENCES public.marketplace_user_listings(id) ON DELETE CASCADE;


--
-- Name: seller_webhook_deliveries seller_webhook_deliveries_event_pk_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.seller_webhook_deliveries
    ADD CONSTRAINT seller_webhook_deliveries_event_pk_fkey FOREIGN KEY (event_pk) REFERENCES public.seller_api_events(id) ON DELETE CASCADE;


--
-- Name: seller_webhook_deliveries seller_webhook_deliveries_grant_id_fkey; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.seller_webhook_deliveries
    ADD CONSTRAINT seller_webhook_deliveries_grant_id_fkey FOREIGN KEY (grant_id) REFERENCES public.seller_api_grants(id) ON DELETE CASCADE;


--
-- PostgreSQL database dump complete
--
