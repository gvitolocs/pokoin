-- Written with the migration (2026-12-30); never run on production, at most on a throwaway copy.
-- reverts: scripts/sql/177_member_presence.sql
-- db: writer
-- destructive: drops public.member_presence and every "last seen" instant and
-- visibility choice in it; messages, conversations and accounts are untouched.

-- Reverting loses only the answer to "when was this person last here": the chat
-- handlers read the table through one guarded lookup, so when it is gone they
-- report unknown presence and the web shows nothing under the name. No writer
-- fails — an upsert into a missing table is caught and logged at most once a
-- minute, and the switch in the account settings reports that it could not
-- save. Nothing else in the schema refers to this table, and no other feature
-- reads it. Re-applying 177 restores it empty; a member's row returns the next
-- time they are active in a conversation.

begin;
set local lock_timeout = '3s';

do $$ begin
  if pg_is_in_recovery() then raise exception 'refusing to run on a replica'; end if;
end $$;

drop table if exists public.member_presence;

commit;
