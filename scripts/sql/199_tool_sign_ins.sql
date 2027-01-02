-- scripts/sql/199_tool_sign_ins.sql
-- db: writer
-- phase: expand
--
-- Connect a command line tool to an account (docs/TOOL_SIGN_IN.md).
--
-- One row per code that `pokoin login` shows. POST /api/tool-sign-in/start writes it, a signed-in browser moves it on
-- (look, answer), and the tool that holds the secret collects the token once (poll). Only SHA-256 hashes of the code and
-- of the secret are kept, and the token itself is written to no table. A row lives for five minutes; `start` removes the
-- ones that ran out. `access` and `days` are what was asked for, so an answer can only lower them.
--
-- The three columns on seller_api_grants carry what a token granted this way needs: when it stops working, and how many
-- writes it did today. A token made by hand leaves all three null or zero and behaves exactly as before.
-- Apply on the marketplace writer, from where it replicates to the read replica. Additive, and empty at the start.

create table if not exists public.tool_sign_ins (
  code_hash    text primary key,
  secret_hash  text not null,
  number       integer not null check (number between 10 and 99),
  numbers      integer[] not null check (cardinality(numbers) = 3 and number = any (numbers)),
  state        text not null default 'pending'
               check (state in ('pending', 'seen', 'approved', 'refused', 'used')),
  client       text not null,
  label        text not null default '',
  access       text not null check (access in ('read', 'sell')),
  days         integer not null check (days in (30, 90, 180)),
  browser      text not null default '',
  country      text not null default '',
  firebase_uid text,
  created_at   timestamptz not null default now(),
  expires_at   timestamptz not null,
  check (state in ('pending') or firebase_uid is not null)
);

create index if not exists tool_sign_ins_expires_idx
  on public.tool_sign_ins (expires_at);

alter table public.seller_api_grants add column if not exists expires_at timestamptz;
alter table public.seller_api_grants add column if not exists writes_on  date;
alter table public.seller_api_grants add column if not exists writes     integer not null default 0;

-- The nightly set import may read new tables by default. Not this one.
do $$
begin
  if exists (select 1 from pg_roles where rolname = 'pokoin_newset_writer') then
    revoke all on public.tool_sign_ins from pokoin_newset_writer;
  end if;
end
$$;
