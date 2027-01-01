-- scripts/sql-reverts/195_device_sign_ins.revert.sql
-- reverts: scripts/sql/195_device_sign_ins.sql
-- db: writer
-- destructive: drops codes that live for two minutes; no account data
--
-- Takes back 195. Nothing of value is in the table: a row lives for about two minutes. Without it /auth shows no code for
-- a phone, and every other way to sign in goes on working.
do $$ begin if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if; end $$;

drop table if exists public.device_sign_ins;
