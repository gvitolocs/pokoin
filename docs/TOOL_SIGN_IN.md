# Connecting a command line tool

A terminal that wants to work with a Pokoin shop — `pokoin login` — asks to be connected instead of signed in. It prints a
link and a two-digit number; a person who is already signed in opens the link on any device, sees what is asking and what it
wants to be allowed to do, and taps that number out of three. The terminal gets a seller API token that can only do what the
person agreed to, and only until the day it was given. No password and no endless key ever sits on the machine.

This is [Sign in with your phone](SIGN_IN_WITH_PHONE.md) turned at a tool: the same drawing of a code, secret and three
numbers, and a token instead of a sign-in. The two are kept apart on purpose — separate table, separate routes — so a code of
one is never accepted by the other.

## The steps

| Who | Call | What happens |
| --- | --- | --- |
| Terminal | `POST /api/tool-sign-in/start` with `client`, `label`, `access` (`read` or `sell`) and `days` (30, 90 or 180) | Gets a `code` (goes into the link and the QR), a `secret` (never leaves the process), the `number`, and a `verifyUrl`. Only SHA-256 hashes of the code and the secret are kept, beside what was asked for |
| Terminal | `POST /api/tool-sign-in/poll` with code and secret | Every 2 seconds: `pending`, `seen`, `refused`, `limit`, `expired` or `approved` |
| Person | opens `https://pokoin.com/app/connect#<code>` | The code is in the fragment, which browsers never send to a server |
| Person | `POST /api/tool-sign-in/look` (signed in) | Ties the ask to this account, and shows the tool, the kind of machine, the country, what it wants to do and for how long, and three numbers. It does not say which number is right |
| Person | `POST /api/tool-sign-in/answer` (signed in) | The right number approves. `access` and `days` in the same call lower what was asked for — reading instead of selling, a shorter length — and can never raise it. A wrong number, "It wasn't me" or silence ends the ask; there is no second try |
| Terminal | the next poll | The token, once: `{ token, access, expiresAt, account }`, written in the same transaction that spends the code |
| Pokoin | after that answer | The account's own address is mailed what was connected — which machine, from which country, "can look" or "can look and sell", until which day — with a link to the tokens page to end it. The token is never in the mail, and a mail that fails is only logged |
| Terminal | `POST /api/tool-sign-in/end`, with the token as its own bearer | The token stops working. A machine that is being wiped asks twice and is answered 200 both times |

Only `pokoin-cli` is answered for today: a tool Pokoin does not know gets no code, because the person would be shown a name
that does not match what is asking. `label` is one of macOS, Linux, Windows or Computer, whatever the terminal says it runs.

## Times

A code waits 5 minutes. A person who looks has at least 45 seconds to answer, and an approval at least 15 seconds to be
collected. A token lives 30, 90 or 180 days — the ask chooses, the person can cut it shorter — and Pokoin stops answering
with it the moment it is past. That answer is the one a revoked token gets, so nothing tells the caller which of the two it
was, and a token that ran out holds no place of the ten an account may have live.

A token that may sell is allowed 500 changes of the shop per UTC day, counted before the change is made; the 501st is refused
with 429 and a `Retry-After` of the time until midnight. Reading the shop is never counted.

## What protects an account

- The two-digit number ties the terminal to the screen the person is looking at, and one wrong tap ends the ask.
- The person is told, in words, what the tool will be allowed to do and until when, and can cut both down. Reading is the
  smallest answer: such a token cannot change the shop at all.
- Whoever photographs the link or the QR code has the code but not the secret, and collects nothing.
- A token is never stored in the clear and never logged: the grant keeps its SHA-256 hash and a prefix, and the token itself
  exists in one answer of one poll.
- Every move is one conditional SQL statement on the writer (`tool_sign_ins`), so nothing happens twice, and two terminals
  polling one approved code get one token between them.
- A code that is unknown, used, run out or somebody else's always gets the same answer, and no step says which of the four.
- Ten live tokens per account at most. A code answered while the account has its ten answers `limit` and stays answered, so
  the next revoke or expiry lets it through. The tokens are listed with what each is for and when it stops, and revoked from
  there (`/api/seller-api-grants`).
- Calls are limited per address (`api-common/src/security.rs`) and the person's two steps per account.
- Nothing of this exchange may be cached and nothing is readable from another origin: every answer carries `no-store` and no
  CORS header.
- A tool token is a seller API token and nothing more: it signs nobody in, it is refused by the Card Rails connector, and it
  is given no webhook and no signing secret. See [the seller API](SELLER_API.md).

## Where it lives

`crates/commerce/src/tool_sign_in.rs` (the rules and the storage), `crates/commerce/src/handlers/tool_sign_in.rs` (the five
routes), `crates/commerce/src/seller_api.rs` (the token, its two scopes, its expiry and its day of writes),
`scripts/sql/199_tool_sign_ins.sql`, `crates/commerce/tests/tool_sign_in.rs`, and the routes as documented in `docs/API.md`
and `docs/SELLER_API.md`. The code, the secret, the three numbers and the country are shared with
`crates/accounts/src/domain/device_sign_in.rs`, so one drawing is kept in one place and two tables use it.

## Order and way back

`scripts/sql/199_tool_sign_ins.sql` runs before the release that reads it: the application names the columns it adds, so a
release deployed onto a database without them answers no tool token and no hand-made one either.

Before going back to an older release, end the tool tokens —
`update seller_api_grants set revoked_at = now() where scope like 'tool:%' and revoked_at is null` — because the older one
knows neither their end date nor their day of writes and would keep serving them as if they were ordinary tokens.
