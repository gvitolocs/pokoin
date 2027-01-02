-- scripts/sql-reverts/199_tool_sign_ins.revert.sql
-- reverts: scripts/sql/199_tool_sign_ins.sql
-- db: writer
-- destructive: drops codes that live for five minutes and the three columns a token granted by one fills
--
-- Takes back 199. Nothing of value is in the table: a row lives for five minutes. The columns go with it, so the tokens
-- handed out this way lose their expiry and their write count; `seller:stock` and connector tokens never filled them and
-- keep working. Without the table `pokoin login` shows no code, and every other way to sign in goes on working.
do $$ begin if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if; end $$;

drop table if exists public.tool_sign_ins;

alter table public.seller_api_grants drop column if exists expires_at;
alter table public.seller_api_grants drop column if exists writes_on;
alter table public.seller_api_grants drop column if exists writes;
