//! "Sign in with your phone" (`docs/SIGN_IN_WITH_PHONE.md`): `/auth` shows a QR, a phone that is already signed in
//! opens it, taps the number the computer shows, and the computer collects a sign-in for the same account.
//!
//! One request moves `pending` → `seen` → `approved` → `used`, or ends as `refused`, and is gone after its time. Every
//! move is one conditional statement, so of two callers that arrive together only one moves it. The code (in the QR)
//! and the secret (only in the computer's page) are both bearer secrets and are stored as SHA-256 hashes.

use base64::Engine;
use rand::seq::SliceRandom;
use rand::Rng;
use serde_json::Value as Json;

use super::cardrails::{b64url, code_hash};
use crate::error::Result;
use crate::sql::{row_i64, row_text, MarketplaceDb, SqlParam};

/// How long a code may wait for a phone.
pub const LIFE_SECONDS: i64 = 90;
/// What a phone that has just looked is given at least, to read and to tap.
pub const LOOK_SECONDS: i64 = 45;
/// What the computer is given at least, to collect an approval.
pub const COLLECT_SECONDS: i64 = 15;
/// How often the computer asks.
pub const POLL_MS: i64 = 2000;
/// Looks, and answers, per account in [`ACCOUNT_WINDOW_SECONDS`].
pub const ACCOUNT_LIMIT: i64 = 20;
pub const ACCOUNT_WINDOW_SECONDS: u64 = 600;

const CODE_BYTES: usize = 16;
const SECRET_BYTES: usize = 32;
/// Base64url lengths of the two, without padding.
pub const CODE_LEN: usize = 22;
pub const SECRET_LEN: usize = 43;

fn random_text<const N: usize>() -> String {
    let mut bytes = [0u8; N];
    rand::thread_rng().fill(&mut bytes[..]);
    b64url().encode(bytes)
}

fn is_token(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn is_code(value: &str) -> bool {
    is_token(value, CODE_LEN)
}

pub fn is_secret(value: &str) -> bool {
    is_token(value, SECRET_LEN)
}

/// The two secrets of a request that is answered somewhere else: the code, which is shown around (a QR, a screen), and
/// the secret, which only the caller keeps and which is what collects the answer. `tool_sign_ins` asks for the same
/// pair, so the lengths of the two are one rule and not two.
pub fn new_code_and_secret() -> (String, String) {
    (random_text::<CODE_BYTES>(), random_text::<SECRET_BYTES>())
}

/// Three two-digit numbers, two of them nonsense, with the right one in a shuffled place: the person taps one out of
/// three, so a screenshot or a shoulder-glance at the screen is not enough to answer for them.
pub fn three_numbers() -> (i64, [i64; 3]) {
    let mut rng = rand::thread_rng();
    let mut numbers = [0i64; 3];
    for (slot, pick) in numbers
        .iter_mut()
        .zip(rand::seq::index::sample(&mut rng, 90, 3))
    {
        *slot = 10 + pick as i64;
    }
    let number = numbers[0];
    numbers.shuffle(&mut rng);
    (number, numbers)
}

/// What `start` hands to the computer, and the row it leaves behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewDeviceSignIn {
    pub code: String,
    pub secret: String,
    pub row: DeviceSignInRow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceSignInRow {
    pub code_hash: String,
    pub secret_hash: String,
    pub number: i64,
    /// The right number and two others, in the order the phone shows them.
    pub numbers: [i64; 3],
    pub browser: String,
    pub country: String,
}

pub fn new_device_sign_in(user_agent: &str, country: &str) -> NewDeviceSignIn {
    let (code, secret) = new_code_and_secret();
    let (number, numbers) = three_numbers();
    NewDeviceSignIn {
        row: DeviceSignInRow {
            code_hash: code_hash(&code),
            secret_hash: code_hash(&secret),
            number,
            numbers,
            browser: browser_label(user_agent),
            country: country.to_string(),
        },
        code,
        secret,
    }
}

/// "Chrome on Windows", made only of names from these lists: what a caller sends never reaches a phone's screen.
pub fn browser_label(user_agent: &str) -> String {
    const BROWSERS: [(&str, &str); 9] = [
        ("Edg", "Edge"),
        ("OPR/", "Opera"),
        ("SamsungBrowser/", "Samsung Internet"),
        ("Vivaldi/", "Vivaldi"),
        ("FxiOS/", "Firefox"),
        ("Firefox/", "Firefox"),
        ("CriOS/", "Chrome"),
        ("Chrome/", "Chrome"),
        ("Safari/", "Safari"),
    ];
    const SYSTEMS: [(&str, &str); 7] = [
        ("iPhone", "iPhone"),
        ("iPad", "iPad"),
        ("Android", "Android"),
        ("CrOS", "ChromeOS"),
        ("Windows", "Windows"),
        ("Mac OS X", "Mac"),
        ("Linux", "Linux"),
    ];
    let named = |list: &[(&str, &'static str)]| {
        list.iter()
            .find(|(mark, _)| user_agent.contains(mark))
            .map(|(_, name)| *name)
    };
    let browser = named(&BROWSERS).unwrap_or("Browser");
    match named(&SYSTEMS) {
        Some(system) => format!("{browser} on {system}"),
        None => browser.to_string(),
    }
}

/// Two capital letters from Cloudflare's country header, or `""`: not for the EU as a whole, unknown places and Tor.
pub fn country_code(header: &str) -> String {
    let code = header.trim().to_ascii_uppercase();
    let plain = code.len() == 2 && code.bytes().all(|b| b.is_ascii_uppercase());
    if plain && !matches!(code.as_str(), "EU" | "XX") {
        code
    } else {
        String::new()
    }
}

/// What the phone is shown. It never says which number is right.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceLook {
    pub browser: String,
    pub country: String,
    pub numbers: [i64; 3],
    pub expires_in_ms: i64,
}

/// What the computer is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DevicePoll {
    Pending {
        expires_in_ms: i64,
    },
    Seen {
        expires_in_ms: i64,
    },
    Refused,
    /// The sign-in of this account; no later poll gets it again.
    Approved {
        uid: String,
    },
    Expired,
}

/// Shared by every API instance. Postgres in production (`device_sign_ins` on the writer), in memory under test.
#[async_trait::async_trait]
pub trait DeviceSignInStore: Send + Sync + 'static {
    async fn start(&self, row: DeviceSignInRow) -> Result<()>;
    /// Shows a waiting request to `uid` and ties it to that account. `None` when there is nothing for this account.
    async fn look(&self, code_hash: &str, uid: &str) -> Result<Option<DeviceLook>>;
    /// `Some(true)` approved, `Some(false)` refused (`number: None`, or a wrong one), `None` when it was not for `uid`
    /// to answer. One answer ends the question.
    async fn answer(&self, code_hash: &str, uid: &str, number: Option<i64>)
        -> Result<Option<bool>>;
    async fn poll(&self, code_hash: &str, secret_hash: &str) -> Result<DevicePoll>;
}

pub struct PostgresDeviceSignInStore {
    db: MarketplaceDb,
}

impl PostgresDeviceSignInStore {
    pub fn new(db: MarketplaceDb) -> Self {
        Self { db }
    }
}

/// How much of a code's life is left, in the words every statement that shows it to somebody uses.
pub const LEFT_MS: &str =
    "greatest(0, floor(extract(epoch from expires_at - now()) * 1000))::bigint as left_ms";

#[async_trait::async_trait]
impl DeviceSignInStore for PostgresDeviceSignInStore {
    async fn start(&self, row: DeviceSignInRow) -> Result<()> {
        self.db
            .query_json(
                "delete from device_sign_ins where expires_at < now() - interval '10 minutes'",
                &[],
            )
            .await?;
        self.db
            .query_json(
                "insert into device_sign_ins (code_hash, secret_hash, number, numbers, browser, country, expires_at) \
                 values ($1, $2, $3::bigint::integer, $4::bigint[]::integer[], $5, $6, \
                 now() + make_interval(secs => $7::bigint))",
                &[
                    SqlParam::Text(row.code_hash),
                    SqlParam::Text(row.secret_hash),
                    SqlParam::Int(row.number),
                    SqlParam::IntArray(row.numbers.to_vec()),
                    SqlParam::Text(row.browser),
                    SqlParam::Text(row.country),
                    SqlParam::Int(LIFE_SECONDS),
                ],
            )
            .await?;
        Ok(())
    }

    async fn look(&self, code_hash: &str, uid: &str) -> Result<Option<DeviceLook>> {
        let rows = self
            .db
            .query_json(
                &format!(
                    "update device_sign_ins set state = 'seen', firebase_uid = $2, \
                     expires_at = case when state = 'pending' \
                       then greatest(expires_at, now() + make_interval(secs => $3::bigint)) else expires_at end \
                     where code_hash = $1 and expires_at > now() \
                     and (state = 'pending' or (state = 'seen' and firebase_uid = $2)) \
                     returning browser, country, numbers[1]::bigint as first, numbers[2]::bigint as second, \
                     numbers[3]::bigint as third, {LEFT_MS}"
                ),
                &[
                    SqlParam::Text(code_hash.to_string()),
                    SqlParam::Text(uid.to_string()),
                    SqlParam::Int(LOOK_SECONDS),
                ],
            )
            .await?;
        Ok(rows.first().map(|row| DeviceLook {
            browser: row_text(row, "browser"),
            country: row_text(row, "country"),
            numbers: [
                row_i64(row, "first"),
                row_i64(row, "second"),
                row_i64(row, "third"),
            ],
            expires_in_ms: row_i64(row, "left_ms"),
        }))
    }

    async fn answer(
        &self,
        code_hash: &str,
        uid: &str,
        number: Option<i64>,
    ) -> Result<Option<bool>> {
        let rows = self
            .db
            .query_json(
                "update device_sign_ins set \
                 state = case when $3::bigint = number then 'approved' else 'refused' end, \
                 expires_at = greatest(expires_at, now() + make_interval(secs => $4::bigint)) \
                 where code_hash = $1 and firebase_uid = $2 and state = 'seen' and expires_at > now() \
                 returning state",
                &[
                    SqlParam::Text(code_hash.to_string()),
                    SqlParam::Text(uid.to_string()),
                    SqlParam::OptInt(number),
                    SqlParam::Int(COLLECT_SECONDS),
                ],
            )
            .await?;
        Ok(rows.first().map(|row| row_text(row, "state") == "approved"))
    }

    async fn poll(&self, code_hash: &str, secret_hash: &str) -> Result<DevicePoll> {
        let rows = self
            .db
            .query_json(
                &format!(
                    "with collected as ( \
                       update device_sign_ins set state = 'used' \
                       where code_hash = $1 and secret_hash = $2 and state = 'approved' and expires_at > now() \
                       returning firebase_uid) \
                     select 'approved' as state, firebase_uid as uid, 0::bigint as left_ms from collected \
                     union all \
                     select state, '' as uid, {LEFT_MS} from device_sign_ins \
                     where code_hash = $1 and secret_hash = $2 and expires_at > now() \
                     and state in ('pending', 'seen', 'refused')"
                ),
                &[SqlParam::Text(code_hash.to_string()), SqlParam::Text(secret_hash.to_string())],
            )
            .await?;
        Ok(rows.first().map_or(DevicePoll::Expired, poll_of_row))
    }
}

fn poll_of_row(row: &Json) -> DevicePoll {
    let expires_in_ms = row_i64(row, "left_ms");
    match row_text(row, "state").as_str() {
        "pending" => DevicePoll::Pending { expires_in_ms },
        "seen" => DevicePoll::Seen { expires_in_ms },
        "refused" => DevicePoll::Refused,
        "approved" => DevicePoll::Approved {
            uid: row_text(row, "uid"),
        },
        _ => DevicePoll::Expired,
    }
}

/// The same rules without a database, on a clock a test can move.
#[derive(Default)]
pub struct MemoryDeviceSignInStore {
    rows: std::sync::Mutex<std::collections::HashMap<String, MemoryRow>>,
    now_ms: std::sync::atomic::AtomicI64,
}

struct MemoryRow {
    row: DeviceSignInRow,
    state: &'static str,
    uid: String,
    expires_ms: i64,
}

impl MemoryDeviceSignInStore {
    pub fn advance(&self, seconds: i64) {
        self.now_ms
            .fetch_add(seconds * 1000, std::sync::atomic::Ordering::SeqCst);
    }

    /// The right number of a request, which only its computer knows.
    pub fn number(&self, code: &str) -> i64 {
        self.rows.lock().expect("rows")[&code_hash(code)].row.number
    }

    fn with<T>(
        &self,
        code_hash: &str,
        act: impl FnOnce(&mut MemoryRow, i64) -> Option<T>,
    ) -> Option<T> {
        let now = self.now_ms.load(std::sync::atomic::Ordering::SeqCst);
        let mut rows = self.rows.lock().expect("rows");
        let row = rows.get_mut(code_hash).filter(|row| row.expires_ms > now)?;
        act(row, now)
    }
}

#[async_trait::async_trait]
impl DeviceSignInStore for MemoryDeviceSignInStore {
    async fn start(&self, row: DeviceSignInRow) -> Result<()> {
        let now = self.now_ms.load(std::sync::atomic::Ordering::SeqCst);
        let key = row.code_hash.clone();
        let entry = MemoryRow {
            row,
            state: "pending",
            uid: String::new(),
            expires_ms: now + LIFE_SECONDS * 1000,
        };
        self.rows.lock().expect("rows").insert(key, entry);
        Ok(())
    }

    async fn look(&self, code_hash: &str, uid: &str) -> Result<Option<DeviceLook>> {
        Ok(self.with(code_hash, |entry, now| {
            match entry.state {
                "pending" => entry.expires_ms = entry.expires_ms.max(now + LOOK_SECONDS * 1000),
                "seen" if entry.uid == uid => {}
                _ => return None,
            }
            entry.state = "seen";
            entry.uid = uid.to_string();
            Some(DeviceLook {
                browser: entry.row.browser.clone(),
                country: entry.row.country.clone(),
                numbers: entry.row.numbers,
                expires_in_ms: entry.expires_ms - now,
            })
        }))
    }

    async fn answer(
        &self,
        code_hash: &str,
        uid: &str,
        number: Option<i64>,
    ) -> Result<Option<bool>> {
        Ok(self.with(code_hash, |entry, now| {
            if entry.state != "seen" || entry.uid != uid {
                return None;
            }
            let right = number == Some(entry.row.number);
            entry.state = if right { "approved" } else { "refused" };
            entry.expires_ms = entry.expires_ms.max(now + COLLECT_SECONDS * 1000);
            Some(right)
        }))
    }

    async fn poll(&self, code_hash: &str, secret_hash: &str) -> Result<DevicePoll> {
        let told = self.with(code_hash, |entry, now| {
            if entry.row.secret_hash != secret_hash {
                return None;
            }
            let expires_in_ms = entry.expires_ms - now;
            match entry.state {
                "pending" => Some(DevicePoll::Pending { expires_in_ms }),
                "seen" => Some(DevicePoll::Seen { expires_in_ms }),
                "refused" => Some(DevicePoll::Refused),
                "approved" => {
                    entry.state = "used";
                    Some(DevicePoll::Approved {
                        uid: entry.uid.clone(),
                    })
                }
                _ => None,
            }
        });
        Ok(told.unwrap_or(DevicePoll::Expired))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_request_has_three_different_numbers_and_keeps_only_hashes() {
        for _ in 0..500 {
            let made = new_device_sign_in("", "DK");
            assert!(is_code(&made.code) && is_secret(&made.secret));
            let [a, b, c] = made.row.numbers;
            assert!(a != b && b != c && a != c);
            assert!(made.row.numbers.iter().all(|n| (10..=99).contains(n)));
            assert!(made.row.numbers.contains(&made.row.number));
            assert_eq!(made.row.code_hash, code_hash(&made.code));
            let kept = format!("{:?}", made.row);
            assert!(!kept.contains(&made.code) && !kept.contains(&made.secret));
        }
    }

    #[test]
    fn the_right_number_stands_in_every_place() {
        let places: std::collections::HashSet<_> = (0..300)
            .map(|_| new_device_sign_in("", "").row)
            .map(|row| row.numbers.iter().position(|n| *n == row.number))
            .collect();
        assert_eq!(places.len(), 3);
    }

    #[test]
    fn a_browser_is_named_from_the_list_and_never_quoted() {
        for (agent, label) in [
            ("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/145.0.0.0 Safari/537.36", "Chrome on Windows"),
            ("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/145.0.0.0 Safari/537.36 Edg/145.0.0.0", "Edge on Windows"),
            ("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/19.1 Safari/605.1.15", "Safari on Mac"),
            ("Mozilla/5.0 (X11; Linux x86_64; rv:148.0) Gecko/20100101 Firefox/148.0", "Firefox on Linux"),
            ("Mozilla/5.0 (iPhone; CPU iPhone OS 19_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/19.1 Mobile/15E148 Safari/604.1", "Safari on iPhone"),
            ("Mozilla/5.0 (iPad; CPU OS 19_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) CriOS/145.0 Mobile/15E148 Safari/604.1", "Chrome on iPad"),
            ("Mozilla/5.0 (Linux; Android 16; SM-S911B) AppleWebKit/537.36 (KHTML, like Gecko) SamsungBrowser/29.0 Chrome/136.0.0.0 Mobile Safari/537.36", "Samsung Internet on Android"),
            ("Mozilla/5.0 (X11; CrOS x86_64 16000) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/145.0.0.0 Safari/537.36", "Chrome on ChromeOS"),
            ("", "Browser"),
            ("Your bank, tap 47 <b>now</b>", "Browser"),
        ] {
            assert_eq!(browser_label(agent), label);
        }
    }

    #[test]
    fn a_country_is_two_letters_or_nothing() {
        for (header, code) in [
            ("dk", "DK"),
            (" IT ", "IT"),
            ("XX", ""),
            ("T1", ""),
            ("EU", ""),
            ("", ""),
            ("DNK", ""),
        ] {
            assert_eq!(country_code(header), code);
        }
    }

    #[test]
    fn only_whole_tokens_are_taken() {
        assert!(is_code(&"a".repeat(CODE_LEN)) && is_secret(&"-".repeat(SECRET_LEN)));
        for bad in [
            "",
            "abc",
            &"a".repeat(23),
            &format!("{}!", "a".repeat(21)),
            &"é".repeat(11),
        ] {
            assert!(!is_code(bad), "{bad}");
        }
    }
}
