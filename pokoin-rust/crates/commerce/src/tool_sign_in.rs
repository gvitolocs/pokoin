//! Connecting a command line tool to an account: the whole exchange of `docs/TOOL_SIGN_IN.md`.
//!
//! A terminal asks for a code, shows it as a link and as two large figures, and asks again every couple of seconds.
//! The person answers it in a browser they are already signed in to, and what the terminal collects is not a sign-in
//! but a seller API token that ends on its own day. So a token cannot be traded for a session, and neither kind of
//! code is ever looked for in the other's table: the phone's routes and these ones share the drawing of a code and the
//! rules of a state machine, and nothing else.
//!
//! What is kept is only SHA-256 hashes, of the code, of the secret, and of the token. One request moves
//! `pending` → `seen` → `approved` → `used`, or ends as `refused`, and every move is one conditional statement, so of
//! two callers that arrive together only one gets the token.
//!
//! The rules a code lives by are the phone flow's, and this module says only where they differ: a code waits five
//! minutes instead of ninety seconds, because the person may have to sign in before they can answer, and an answer can
//! lower what was asked for but never raise it.
#![allow(clippy::result_large_err)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Mutex;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};

use pokoin_accounts::domain::cardrails::code_hash;
use pokoin_accounts::domain::device_sign_in as phone;

use crate::domain::notify;
use crate::error::ApiError;
use crate::seller_api as api;

/// How long a code may wait for an answer. The phone's own ninety seconds is too short for a terminal: the person in
/// front of the browser may not be signed in yet.
pub const LIFE_SECONDS: i64 = 300;
/// How often the terminal asks.
pub const POLL_MS: i64 = phone::POLL_MS;
/// The only tool that can ask today. A second one is a longer list here and in `clean_client`.
pub const CLIENT: &str = api::CLIENT_TOOL;
/// The same tool as a person is told its name: in words someone wrote, not the word a program passes.
pub const CLIENT_NAME: &str = "Pokoin CLI";
/// The page where a person sees the tokens of their account and ends one.
pub const TOKENS_PAGE: &str = "https://pokoin.com/profile";
/// What a code may be asked for. `sell` rides on top of `read`, which is the word for everything else: a tool that
/// asks for a right this list has not got is connected for reading.
pub const READ: &str = "read";
pub const SELL: &str = "sell";
/// How long a token may be asked to live, in days.
pub const DAYS: [i64; 3] = [30, 90, 180];
pub const DEFAULT_DAYS: i64 = 90;
/// What anything the terminal calls itself besides these three is shown as.
pub const OTHER_LABEL: &str = "Computer";

/// The client a body asked for, when this Pokoin answers for it. A tool that is not on the list gets no code, because
/// the person would be shown a name that does not match what is asking.
pub fn clean_client(raw: &str) -> Option<&'static str> {
    (raw.trim() == CLIENT).then_some(CLIENT)
}

/// One of the four names, and never a word the terminal chose: it may say it runs on `Windows 11 Home`, or on nothing
/// at all, and what the person is shown has to be a sentence they can read.
pub fn clean_label(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "macos" => "macOS",
        "linux" => "Linux",
        "windows" => "Windows",
        _ => OTHER_LABEL,
    }
}

pub fn clean_access(raw: &str) -> &'static str {
    if raw.trim() == SELL {
        SELL
    } else {
        READ
    }
}

/// One of the three lengths, or the middle one.
pub fn clean_days(raw: Option<i64>) -> i64 {
    raw.filter(|days| DAYS.contains(days))
        .unwrap_or(DEFAULT_DAYS)
}

/// The page a person opens to answer the code. The code is in the fragment, so it never reaches a log, a Referer or a
/// history entry of the site.
pub fn verify_url(code: &str) -> String {
    format!("https://pokoin.com/app/connect#{code}")
}

/// The notice the owner gets once a tool has its token, in the words the approve page used: which
/// machine, from which country, what it may do, until which day, and how to take it back. Never the
/// token and never the address — the mail is a notice and not a credential, and it goes to the
/// account's own address.
pub fn connected_mail(
    label: &str,
    country: &str,
    access: &str,
    expires_at: DateTime<Utc>,
) -> notify::EmailMessage {
    let system = if label.is_empty() { OTHER_LABEL } else { label };
    let allowed = if access == SELL {
        "look and sell"
    } else {
        "look"
    };
    let day = expires_at.format("%Y-%m-%d").to_string();
    let subject = format!("{} was connected to your account", CLIENT_NAME);
    // A terminal behind a proxy the site could not place is not worth a line about an unknown.
    let place = (!country.is_empty()).then_some(country);

    let mut lines = vec![
        format!("{subject}."),
        String::new(),
        format!("System: {system}"),
    ];
    if let Some(place) = place {
        lines.push(format!("Country: {place}"));
    }
    lines.extend([
        format!("It can {allowed}."),
        format!("Until {day}."),
        String::new(),
        format!("Not you? Remove it: {page}", page = TOKENS_PAGE),
    ]);

    let rows = place
        .map(|place| {
            format!(
                "<li><strong>Country:</strong> {}</li>",
                notify::escape_html(place)
            )
        })
        .unwrap_or_default();
    let html = format!(
        r#"<div style="font-family:Inter,Arial,sans-serif;line-height:1.6;color:#0f172a">
      <h1 style="margin:0 0 16px">{heading}</h1>
      <p>A command line tool took a token from your account. This is what it was given.</p>
      <ul>
        <li><strong>System:</strong> {system}</li>
        {rows}
        <li><strong>It can</strong> {allowed}</li>
        <li><strong>Until</strong> {day}</li>
      </ul>
      <p style="margin-top:20px">Not you? <a href="{page}">Remove it</a> — every token of your account is listed on that page.</p>
    </div>"#,
        heading = notify::escape_html(&subject),
        system = notify::escape_html(system),
        page = TOKENS_PAGE,
    );
    notify::EmailMessage {
        subject,
        text: lines.join("\n"),
        html,
    }
}

/// What `start` writes: the same fields a phone sign-in keeps, and the three it was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolRow {
    pub code_hash: String,
    pub secret_hash: String,
    pub number: i64,
    /// The right number and two others, in the order the page shows them.
    pub numbers: [i64; 3],
    pub label: String,
    pub access: String,
    pub days: i64,
    pub browser: String,
    pub country: String,
}

/// What the terminal is handed, and the row it leaves behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewToolSignIn {
    pub code: String,
    pub secret: String,
    pub row: ToolRow,
}

pub fn new_tool_sign_in(
    label: &str,
    access: &str,
    days: i64,
    user_agent: &str,
    country: &str,
) -> NewToolSignIn {
    let (code, secret) = phone::new_code_and_secret();
    let (number, numbers) = phone::three_numbers();
    NewToolSignIn {
        row: ToolRow {
            code_hash: code_hash(&code),
            secret_hash: code_hash(&secret),
            number,
            numbers,
            label: label.to_string(),
            access: access.to_string(),
            days,
            browser: phone::browser_label(user_agent),
            country: country.to_string(),
        },
        code,
        secret,
    }
}

/// What the person is shown before they answer. Which of the three numbers is right is not in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolLook {
    pub client: String,
    pub label: String,
    pub country: String,
    pub access: String,
    pub days: i64,
    pub numbers: [i64; 3],
    pub expires_in_ms: i64,
}

/// What the terminal is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolPoll {
    Pending {
        expires_in_ms: i64,
    },
    Seen {
        expires_in_ms: i64,
    },
    Refused,
    /// The token of this account, written in the same transaction that used the code. Shown once, and
    /// never stored.
    /// The token, once. `label` and `country` say what was connected and from where, which is what the
    /// owner is then told: the token itself goes nowhere else.
    Approved {
        uid: String,
        token: String,
        label: String,
        country: String,
        access: String,
        expires_at: DateTime<Utc>,
    },
    /// Approved, and the account has its ten live tokens. The code stays approved, so the next poll gets
    /// the token as soon as one of them is revoked or runs out.
    Limit,
    Expired,
}

/// Shared by every API instance. Postgres in production (`tool_sign_ins`, and the token in
/// `seller_api_grants`), in memory under test.
#[async_trait]
pub trait ToolSignInStore: Send + Sync + 'static {
    async fn start(&self, row: ToolRow) -> Result<(), ApiError>;
    /// Shows a waiting request to `uid` and ties it to that account, by the hash of its code. `None`
    /// when there is nothing for this account, which is the answer a code that is not theirs gets too.
    async fn look(&self, code: &str, uid: &str) -> Result<Option<ToolLook>, ApiError>;
    /// The person's answer. `access` and `days` are what they chose, and can only lower what the tool
    /// asked for. `Some(true)` approved, `Some(false)` refused, `None` when it was not for `uid` to
    /// answer. One answer ends the question.
    async fn answer(
        &self,
        code: &str,
        uid: &str,
        number: Option<i64>,
        access: Option<&str>,
        days: Option<i64>,
    ) -> Result<Option<bool>, ApiError>;
    /// Both halves of what `start` answered, as hashes: a code without its secret collects nothing.
    async fn poll(&self, code: &str, secret: &str) -> Result<ToolPoll, ApiError>;
    /// The token stops working. Not knowing it, and having ended it already, are both success: only the
    /// holder of a token can ask, and they get the answer they asked for either way.
    async fn end(&self, token: &str) -> Result<(), ApiError>;
}

pub struct PostgresToolSignInStore {
    db: PgPool,
}

impl PostgresToolSignInStore {
    pub fn new(db: PgPool) -> Self {
        Self { db }
    }
}

#[async_trait]
impl ToolSignInStore for PostgresToolSignInStore {
    async fn start(&self, row: ToolRow) -> Result<(), ApiError> {
        sqlx::query(
            "delete from public.tool_sign_ins where expires_at < now() - interval '10 minutes'",
        )
        .execute(&self.db)
        .await
        .map_err(api::store_error)?;
        sqlx::query(
            "insert into public.tool_sign_ins (code_hash, secret_hash, number, numbers, client, label, \
             access, days, browser, country, expires_at) \
             values ($1, $2, $3, $4::integer[], $5, $6, $7, $8, $9, $10, now() + make_interval(secs => $11))",
        )
        .bind(&row.code_hash)
        .bind(&row.secret_hash)
        .bind(row.number as i32)
        .bind(row.numbers.iter().map(|number| *number as i32).collect::<Vec<i32>>())
        .bind(CLIENT)
        .bind(&row.label)
        .bind(&row.access)
        .bind(row.days as i32)
        .bind(&row.browser)
        .bind(&row.country)
        .bind(LIFE_SECONDS as i32)
        .execute(&self.db)
        .await
        .map_err(api::store_error)?;
        Ok(())
    }

    async fn look(&self, code: &str, uid: &str) -> Result<Option<ToolLook>, ApiError> {
        let row = sqlx::query(&format!(
            "update public.tool_sign_ins set state = 'seen', firebase_uid = $2, \
             expires_at = case when state = 'pending' \
               then greatest(expires_at, now() + make_interval(secs => $3::bigint)) else expires_at end \
             where code_hash = $1 and expires_at > now() \
             and (state = 'pending' or (state = 'seen' and firebase_uid = $2)) \
             returning client, label, country, access, days, numbers[1]::bigint as first, \
             numbers[2]::bigint as second, numbers[3]::bigint as third, {}",
            phone::LEFT_MS
        ))
        .bind(code)
        .bind(uid)
        .bind(phone::LOOK_SECONDS)
        .fetch_optional(&self.db)
        .await
        .map_err(api::store_error)?;
        Ok(row.map(|row| ToolLook {
            client: row.try_get("client").unwrap_or_default(),
            label: row.try_get("label").unwrap_or_default(),
            country: row.try_get("country").unwrap_or_default(),
            access: row.try_get("access").unwrap_or_default(),
            days: row.try_get::<i32, _>("days").unwrap_or_default() as i64,
            numbers: [
                row.try_get::<i64, _>("first").unwrap_or_default(),
                row.try_get::<i64, _>("second").unwrap_or_default(),
                row.try_get::<i64, _>("third").unwrap_or_default(),
            ],
            expires_in_ms: row.try_get("left_ms").unwrap_or_default(),
        }))
    }

    async fn answer(
        &self,
        code: &str,
        uid: &str,
        number: Option<i64>,
        access: Option<&str>,
        days: Option<i64>,
    ) -> Result<Option<bool>, ApiError> {
        let row = sqlx::query(
            "update public.tool_sign_ins set \
             state = case when $3::bigint = number then 'approved' else 'refused' end, \
             access = case when $4 = 'read' then 'read' else access end, \
             days = coalesce(least(days, $5::integer), days), \
             expires_at = greatest(expires_at, now() + make_interval(secs => $6::bigint)) \
             where code_hash = $1 and firebase_uid = $2 and state = 'seen' and expires_at > now() \
             returning state",
        )
        .bind(code)
        .bind(uid)
        .bind(number)
        .bind(access)
        .bind(days.map(|days| days as i32))
        .bind(phone::COLLECT_SECONDS)
        .fetch_optional(&self.db)
        .await
        .map_err(api::store_error)?;
        Ok(row.map(|row| row.try_get::<String, _>("state").unwrap_or_default() == "approved"))
    }

    async fn poll(&self, code: &str, secret: &str) -> Result<ToolPoll, ApiError> {
        let mut tx = self.db.begin().await.map_err(api::store_error)?;
        let collected = sqlx::query(
            "update public.tool_sign_ins set state = 'used' \
             where code_hash = $1 and secret_hash = $2 and state = 'approved' and expires_at > now() \
             returning firebase_uid as uid, label, country, access, days",
        )
        .bind(code)
        .bind(secret)
        .fetch_optional(&mut *tx)
        .await
        .map_err(api::store_error)?;
        let Some(row) = collected else {
            tx.rollback().await.map_err(api::store_error)?;
            return self.told(code, secret).await;
        };
        let uid: String = row.try_get("uid").map_err(api::store_error)?;
        let label: String = row.try_get("label").map_err(api::store_error)?;
        let country: String = row.try_get("country").map_err(api::store_error)?;
        let access: String = row.try_get("access").map_err(api::store_error)?;
        let days: i64 = row.try_get::<i32, _>("days").map_err(api::store_error)? as i64;
        let Some((token, expires_at)) =
            api::issue_tool_grant(&mut tx, &uid, &label, &access, days).await?
        else {
            // No place for another token, so no code spent either: it stays approved for the next poll.
            tx.rollback().await.map_err(api::store_error)?;
            return Ok(ToolPoll::Limit);
        };
        tx.commit().await.map_err(api::store_error)?;
        Ok(ToolPoll::Approved {
            uid,
            token,
            label,
            country,
            access,
            expires_at,
        })
    }

    async fn end(&self, token: &str) -> Result<(), ApiError> {
        sqlx::query(
            "update public.seller_api_grants set revoked_at = now(), webhook_url = '' \
             where token_hash = $1 and revoked_at is null",
        )
        .bind(api::token_hash(token))
        .execute(&self.db)
        .await
        .map_err(api::store_error)?;
        Ok(())
    }
}

impl PostgresToolSignInStore {
    /// What a code that was not collected is: the same words for one that is unknown, used, run out or
    /// somebody else's.
    async fn told(&self, code: &str, secret: &str) -> Result<ToolPoll, ApiError> {
        let row = sqlx::query(&format!(
            "select state, {} from public.tool_sign_ins \
             where code_hash = $1 and secret_hash = $2 and expires_at > now() \
             and state in ('pending', 'seen', 'refused')",
            phone::LEFT_MS
        ))
        .bind(code)
        .bind(secret)
        .fetch_optional(&self.db)
        .await
        .map_err(api::store_error)?;
        Ok(row.map_or(ToolPoll::Expired, |row| {
            let expires_in_ms = row.try_get::<i64, _>("left_ms").unwrap_or_default();
            match row
                .try_get::<String, _>("state")
                .unwrap_or_default()
                .as_str()
            {
                "pending" => ToolPoll::Pending { expires_in_ms },
                "seen" => ToolPoll::Seen { expires_in_ms },
                "refused" => ToolPoll::Refused,
                _ => ToolPoll::Expired,
            }
        }))
    }
}

/// The same rules without a database, on a clock a test can move. It holds the tokens it handed out so
/// that `end` has something to end.
#[derive(Default)]
pub struct MemoryToolSignInStore {
    held: Mutex<Memory>,
    now_ms: AtomicI64,
}

#[derive(Default)]
struct Memory {
    rows: HashMap<String, MemoryRow>,
    tokens: Vec<MemoryToken>,
}

struct MemoryRow {
    row: ToolRow,
    state: &'static str,
    uid: String,
    expires_ms: i64,
}

struct MemoryToken {
    hash: String,
    uid: String,
    expires_ms: i64,
    revoked: bool,
}

impl MemoryToolSignInStore {
    pub fn advance(&self, seconds: i64) {
        self.now_ms.fetch_add(seconds * 1000, Ordering::SeqCst);
    }

    /// The right number of a request, which only its terminal knows.
    pub fn number(&self, code: &str) -> i64 {
        self.held
            .lock()
            .expect("rows")
            .rows
            .get(&code_hash(code))
            .map_or(0, |row| row.row.number)
    }

    /// How many of this account's tokens still work, which is what `MAX_GRANTS` counts.
    pub fn live_tokens(&self, uid: &str) -> usize {
        let now = self.now();
        self.held
            .lock()
            .expect("rows")
            .tokens
            .iter()
            .filter(|token| token.uid == uid && !token.revoked && token.expires_ms > now)
            .count()
    }

    pub fn revoked(&self, token: &str) -> bool {
        let hash = api::token_hash(token);
        self.held
            .lock()
            .expect("rows")
            .tokens
            .iter()
            .any(|held| held.hash == hash && held.revoked)
    }

    fn now(&self) -> i64 {
        self.now_ms.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl ToolSignInStore for MemoryToolSignInStore {
    async fn start(&self, row: ToolRow) -> Result<(), ApiError> {
        let now = self.now();
        let mut held = self.held.lock().expect("rows");
        held.rows.retain(|_, kept| kept.expires_ms > now - 600_000);
        let key = row.code_hash.clone();
        held.rows.insert(
            key,
            MemoryRow {
                row,
                state: "pending",
                uid: String::new(),
                expires_ms: now + LIFE_SECONDS * 1000,
            },
        );
        Ok(())
    }

    async fn look(&self, code: &str, uid: &str) -> Result<Option<ToolLook>, ApiError> {
        let now = self.now();
        let mut held = self.held.lock().expect("rows");
        let live = held.rows.get_mut(code);
        let Some(entry) = live.filter(|entry| entry.expires_ms > now) else {
            return Ok(None);
        };
        match entry.state {
            "pending" => entry.expires_ms = entry.expires_ms.max(now + phone::LOOK_SECONDS * 1000),
            "seen" if entry.uid == uid => {}
            _ => return Ok(None),
        }
        entry.state = "seen";
        entry.uid = uid.to_string();
        Ok(Some(ToolLook {
            client: CLIENT.to_string(),
            label: entry.row.label.clone(),
            country: entry.row.country.clone(),
            access: entry.row.access.clone(),
            days: entry.row.days,
            numbers: entry.row.numbers,
            expires_in_ms: entry.expires_ms - now,
        }))
    }

    async fn answer(
        &self,
        code: &str,
        uid: &str,
        number: Option<i64>,
        access: Option<&str>,
        days: Option<i64>,
    ) -> Result<Option<bool>, ApiError> {
        let now = self.now();
        let mut held = self.held.lock().expect("rows");
        let live = held.rows.get_mut(code);
        let Some(entry) = live.filter(|entry| entry.expires_ms > now) else {
            return Ok(None);
        };
        if entry.state != "seen" || entry.uid != uid {
            return Ok(None);
        }
        let right = number == Some(entry.row.number);
        entry.state = if right { "approved" } else { "refused" };
        if access == Some(READ) {
            entry.row.access = READ.to_string();
        }
        if let Some(days) = days {
            entry.row.days = entry.row.days.min(days);
        }
        entry.expires_ms = entry.expires_ms.max(now + phone::COLLECT_SECONDS * 1000);
        Ok(Some(right))
    }

    async fn poll(&self, code: &str, secret: &str) -> Result<ToolPoll, ApiError> {
        let now = self.now();
        let mut held = self.held.lock().expect("rows");
        // Held as two fields: the row is followed while the account's live tokens are counted.
        let Memory { rows, tokens } = &mut *held;
        let Some(entry) = rows.get_mut(code).filter(|entry| entry.expires_ms > now) else {
            return Ok(ToolPoll::Expired);
        };
        if entry.row.secret_hash != secret {
            return Ok(ToolPoll::Expired);
        }
        let expires_in_ms = entry.expires_ms - now;
        match entry.state {
            "pending" => Ok(ToolPoll::Pending { expires_in_ms }),
            "seen" => Ok(ToolPoll::Seen { expires_in_ms }),
            "refused" => Ok(ToolPoll::Refused),
            "approved" => {
                let uid = entry.uid.clone();
                let label = entry.row.label.clone();
                let country = entry.row.country.clone();
                let access = entry.row.access.clone();
                let expires_ms = now + entry.row.days * 86_400_000;
                let live = tokens
                    .iter()
                    .filter(|token| token.uid == uid && !token.revoked && token.expires_ms > now)
                    .count();
                if live as i64 >= api::MAX_GRANTS {
                    return Ok(ToolPoll::Limit);
                }
                let token = api::new_token();
                tokens.push(MemoryToken {
                    hash: api::token_hash(&token),
                    uid: uid.clone(),
                    expires_ms,
                    revoked: false,
                });
                entry.state = "used";
                Ok(ToolPoll::Approved {
                    uid,
                    token,
                    label,
                    country,
                    access,
                    expires_at: millis_of(expires_ms),
                })
            }
            _ => Ok(ToolPoll::Expired),
        }
    }

    async fn end(&self, token: &str) -> Result<(), ApiError> {
        let hash = api::token_hash(token);
        for held in &mut self.held.lock().expect("rows").tokens {
            if held.hash == hash {
                held.revoked = true;
            }
        }
        Ok(())
    }
}

/// The instant `since_epoch_ms` names, on a clock a test moves. The epoch is the only other answer,
/// and no test reaches it.
fn millis_of(since_epoch_ms: i64) -> DateTime<Utc> {
    DateTime::<Utc>::from_timestamp_millis(since_epoch_ms).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_nonsense_ask_becomes_the_smallest_one() {
        assert_eq!(clean_access("sell"), SELL);
        for asked in ["read", "", "everything", "SELL", " write"] {
            assert_eq!(clean_access(asked), READ, "{asked}");
        }
        assert_eq!(clean_days(Some(30)), 30);
        for asked in [None, Some(0), Some(60), Some(-90)] {
            assert_eq!(clean_days(asked), DEFAULT_DAYS, "{asked:?}");
        }
    }

    #[test]
    fn a_tool_shows_the_person_four_names_and_one_url() {
        for (asked, shown) in [
            ("macOS", "macOS"),
            ("linux", "Linux"),
            ("Linux", "Linux"),
            ("Windows 11 Home", OTHER_LABEL),
            ("", OTHER_LABEL),
            ("<b>Windows</b>", OTHER_LABEL),
        ] {
            assert_eq!(clean_label(asked), shown, "{asked}");
        }
        assert_eq!(clean_client("pokoin-cli"), Some(CLIENT));
        assert_eq!(clean_client("Pokoin CLI"), None);
        assert_eq!(clean_client(""), None);
        assert_eq!(
            verify_url("abcdefghij0123456789AB"),
            "https://pokoin.com/app/connect#abcdefghij0123456789AB"
        );
    }

    /// The notice, read as the person reads it: what was connected, what it may do, until when, and how
    /// to take it back. No token, and no address — the builder is handed neither.
    #[test]
    fn the_connection_notice_names_the_tool_and_the_way_to_end_it() {
        use chrono::TimeZone;
        let until = Utc.with_ymd_and_hms(2027, 4, 2, 9, 0, 0).unwrap();
        let sold = connected_mail("Linux", "PT", SELL, until);
        assert_eq!(sold.subject, "Pokoin CLI was connected to your account");
        for said in [
            "Pokoin CLI was connected to your account.",
            "System: Linux",
            "Country: PT",
            "It can look and sell.",
            "Until 2027-04-02.",
            "Not you? Remove it: https://pokoin.com/profile",
        ] {
            assert!(
                sold.text.contains(said),
                "the notice says {said}:\n{}",
                sold.text
            );
        }
        assert!(
            sold.html
                .contains("<a href=\"https://pokoin.com/profile\">Remove it</a>"),
            "and links the page: {}",
            sold.html
        );

        // Reading is the smaller answer, and a terminal the site could not place is not worth a line.
        let read = connected_mail("macOS", "", READ, until);
        assert!(read.text.contains("It can look."), "{}", read.text);
        assert!(
            !read.text.contains("sell"),
            "a reader is never told it may sell"
        );
        assert!(
            !read.text.contains("Country:"),
            "nothing known, nothing claimed"
        );

        // What a notice is not: a credential, and not a place for a name to write markup.
        for body in [&sold.text, &sold.html] {
            assert!(!body.contains("pkn_"), "no token in a notice: {body}");
        }
        let hostile = connected_mail("<b>Linux</b>", "PT", READ, until);
        assert!(
            hostile.html.contains("&lt;b&gt;Linux&lt;/b&gt;"),
            "a name is data: {}",
            hostile.html
        );
    }

    #[test]
    fn a_new_ask_keeps_only_hashes_and_its_three_numbers() {
        for _ in 0..200 {
            let made = new_tool_sign_in("Linux", SELL, 90, "", "PT");
            assert!(phone::is_code(&made.code) && phone::is_secret(&made.secret));
            let [a, b, c] = made.row.numbers;
            assert!(a != b && b != c && a != c);
            assert!(made.row.numbers.contains(&made.row.number));
            assert_eq!(made.row.code_hash, code_hash(&made.code));
            assert_eq!(
                (
                    made.row.label.as_str(),
                    made.row.access.as_str(),
                    made.row.days
                ),
                ("Linux", SELL, 90)
            );
            let kept = format!("{:?}", made.row);
            assert!(!kept.contains(&made.code) && !kept.contains(&made.secret));
        }
    }
}
