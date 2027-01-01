-- scripts/sql/195_device_sign_ins.sql
-- db: writer
-- phase: expand
--
-- Sign in with your phone (docs/SIGN_IN_WITH_PHONE.md).
--
-- One row per QR code that /auth shows. POST /api/device-sign-in/start writes it, a signed-in phone moves it on
-- (look, answer), and the computer that holds the secret collects the sign-in once (poll). Only SHA-256 hashes of the
-- code and of the secret are kept. A row lives for about two minutes; `start` removes the ones that ran out.
-- Apply on the marketplace writer, from where it replicates to the read replica. Additive, and empty at the start.

create table if not exists public.device_sign_ins (
  code_hash    text primary key,
  secret_hash  text not null,
  number       integer not null check (number between 10 and 99),
  numbers      integer[] not null check (cardinality(numbers) = 3 and number = any (numbers)),
  state        text not null default 'pending'
               check (state in ('pending', 'seen', 'approved', 'refused', 'used')),
  browser      text not null default '',
  country      text not null default '',
  firebase_uid text,
  created_at   timestamptz not null default now(),
  expires_at   timestamptz not null,
  check (state in ('pending') or firebase_uid is not null)
);

create index if not exists device_sign_ins_expires_idx
  on public.device_sign_ins (expires_at);

-- The nightly set import may read new tables by default. Not this one.
do $$
begin
  if exists (select 1 from pg_roles where rolname = 'pokoin_newset_writer') then
    revoke all on public.device_sign_ins from pokoin_newset_writer;
  end if;
end
$$;
