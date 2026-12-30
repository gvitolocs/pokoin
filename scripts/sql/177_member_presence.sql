-- scripts/sql/177_member_presence.sql
-- db: writer
-- phase: expand
--
-- "online" and "last seen" in messages. A conversation shows how recently the
-- other person was active on the site; the answer has to come with the
-- conversation list and the thread the web already polls, so it cannot be
-- derived on request from Firestore documents (that would be one read per peer)
-- and it must not be a socket, a timer or a second endpoint.
--
-- One row per member: the last moment that member did something that means
-- "active now" (an explicitly active chat call, or sending a message), and
-- whether they let others see it. Only the latest instant is kept — no history,
-- no per-device records, no location. A member who never signed in to chat, and
-- a member whose row was deleted, simply has no row: the answer is unknown and
-- the web shows nothing.
--
-- `visible` is the member's own switch, "Show when I'm online", on by default.
-- It lives here rather than in the account document because the presence read
-- is the only place it is consulted and one row per member keeps that read to
-- a single primary-key lookup for the whole conversation list.
--
-- The primary key is the whole access path: every read is
-- `where uid = any($1)`, so no secondary index is wanted and none is created.
-- `fillfactor = 70` leaves room on each page for the updates that replace
-- `last_seen_at` in place, so a hot row is updated without a page split.
--
-- Apply on the nezopt writer, pokoin_marketplace database. Idempotent.

create table if not exists public.member_presence (
    -- The member's uid, exactly as the accounts service knows it.
    uid text primary key,
    -- The last instant this member looked active. Round-tripped to the minute
    -- by the reader, so a value finer than that carries no extra meaning.
    last_seen_at timestamptz not null,
    -- The member's own choice: false means no one sees their presence, and they
    -- see no one else's either.
    visible boolean not null default true
) with (fillfactor = 70);

comment on table public.member_presence is
  'One row per member: the last instant they were active in messages, and whether they share it. Carries no history, no devices and no timestamps other than the latest; the web reads it with a conversation list or a thread and shows nothing when it is absent, hidden or stale.';
comment on column public.member_presence.last_seen_at is
  'The most recent activity only, never a list. Writers are throttled to one update per member per minute, and readers round it down to the minute.';
comment on column public.member_presence.visible is
  'The member''s own switch. False hides their presence from everyone and hides everyone else''s presence from them.';

-- Least-privilege roles (124), where they exist on this database: the API reads
-- presence as pokoin_api_read / pokoin_api_write and writes it as
-- pokoin_api_write; nothing else touches the table.
do $$
begin
  if exists (select 1 from pg_roles where rolname = 'pokoin_api_write') then
    grant select, insert, update on public.member_presence to pokoin_api_write;
  end if;
  if exists (select 1 from pg_roles where rolname = 'pokoin_api_read') then
    grant select on public.member_presence to pokoin_api_read;
  end if;
end $$;
