-- scripts/sql-reverts/181_cardtrader_link_trigger.revert.sql
-- reverts: scripts/sql/181_cardtrader_link_trigger.sql
-- db: writer
-- destructive: drops the product-link triggers, their function and the digits rule,
-- which stops a link write raising a listing's change number; the listing rows, their
-- numbers, the events already written and their deliveries stay.
--
-- What the release afterwards does: a product link that arrives after its listing is
-- written is in no event. The listing's `ct_product_id` is then whatever the listing's
-- own `ct:` prefix named at the time of its last change, and a link that goes leaves an
-- event naming a product the listing no longer stands on. Nothing else changes: numbers
-- already raised stay raised, because a change number never goes backwards, and the
-- events a raise wrote keep their bodies, their positions and their deliveries.
-- A link change writes no event again: the paragraph of `docs/SELLER_API.md` that this change
-- rewrote — it says a change of the link is a change of the listing, with an event of its own —
-- is false after this revert, and the document has to be put back in the same step, not left
-- promising an event that is never written.
--
-- The order of an undo. Run this while the application build of 179 is up: a raised
-- number and an event are written by that trigger, which stays. Then
-- scripts/sql-reverts/180_listing_revision_floor.revert.sql, which refuses to run
-- while these triggers are on the link table — it is what raised a listing above
-- `marketplace_listing_revision_seq` as a matter of routine, and the floor is what kept
-- the listing's next change above it. With this revert run and 180's not, a listing can
-- still carry a number above the sequence; an ordinary change of it then takes a draw
-- below that, which is the state 180 exists to refuse.

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

-- Triggers first (they depend on the function), then the function, then the digits rule
-- it called. Nothing else calls that rule: 179 keeps its own copy of the text.
drop trigger if exists marketplace_cardtrader_product_links_bump_ins on public.marketplace_cardtrader_product_links;
drop trigger if exists marketplace_cardtrader_product_links_bump_upd on public.marketplace_cardtrader_product_links;
drop trigger if exists marketplace_cardtrader_product_links_bump_del on public.marketplace_cardtrader_product_links;

drop function if exists public.marketplace_listing_link_bump();
drop function if exists public.ct_product_digits(text);

commit;
