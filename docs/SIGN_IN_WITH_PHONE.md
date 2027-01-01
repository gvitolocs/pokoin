# Sign in with your phone

`/auth` on a computer shows a QR code and a two-digit number. A phone that is already signed in to Pokoin scans the code,
sees which browser asks and from which country, and taps the same number out of three. The computer is then signed in as
the same account. Nobody types a password on the computer.

## The steps

| Who | Call | What happens |
| --- | --- | --- |
| Computer | `POST /api/device-sign-in/start` | Gets a `code` (goes into the QR), a `secret` (never leaves the page's memory) and a `number`. The server keeps only SHA-256 hashes of the code and the secret |
| Computer | `POST /api/device-sign-in/poll` with code and secret | Every 2 seconds, only while the page is visible: `pending`, `seen`, `refused`, `expired` or `approved` |
| Phone | opens `https://pokoin.com/app/signin#<code>` | The code is in the fragment, which browsers never send to a server. The page takes it out of the address at once |
| Phone | `POST /api/device-sign-in/look` (signed in) | Ties the request to this account and shows browser, country and three numbers. It does not say which number is right |
| Phone | `POST /api/device-sign-in/answer` (signed in) | The right number approves. A wrong number or "It wasn't me" ends the request; there is no second try |
| Computer | the next poll | Collects a Firebase custom token, once |

## Times

A code waits 90 seconds. A phone that looks has at least 45 seconds to answer. An approval waits at least 15 seconds to be
collected. The page fetches a new code by itself and rests after 5 minutes without anybody at the computer.

## What protects an account

- The two-digit number ties the phone to the screen in front of the person, and one wrong tap ends the request.
- The phone's page says in words what is being allowed, and warns when the request comes from another country.
- Whoever only photographs the QR has the code but not the secret, and cannot collect the sign-in.
- Every step is one conditional SQL statement on the writer (`device_sign_ins`), so nothing happens twice.
- A code that is unknown, used, run out or tied to another account always gets the same answer.
- Calls are limited per address (`api-common/src/security.rs`) and per account.
- `/app/signin` cannot be framed, sends no referrer and stays out of search engines. The answers are `no-store`.

## Where it lives

`crates/accounts/src/domain/device_sign_in.rs` (rules and storage), `crates/accounts/src/handlers/device_sign_in.rs`,
`scripts/sql/195_device_sign_ins.sql`, `market/src/device-sign-in.js` (the computer's side),
`solid/src/components/auth/PhoneSignIn.jsx` and `solid/src/pages/AppSignIn.jsx`.
