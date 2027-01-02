//! Card Rails sign-in ("Sign in with Pokoin") domain logic.
//!
//! Card Rails (`com.pokoin.cardrails`) signs its users in through this
//! account: the app opens `https://pokoin.com/connect/cardrails` in the
//! system browser, the signed-in user taps consent, and `/api/cardrails-authorize`
//! mints a one-time code that redirects to `cardrails://auth/pokoin?code=…`.
//! The Card Rails API then exchanges code + PKCE verifier on
//! `/api/cardrails-token` for the Pokoin identity. OAuth authorization-code
//! with PKCE S256; the code is a bearer secret, so it is stored only as its
//! SHA-256 hash with a 120 second lifetime.
//!
//! When the Card Rails API asks for it (`"grant": true`), a successful
//! exchange also issues a `cardrails:stock` seller grant (the token a seller
//! would otherwise create by hand under Profile → Card Rails & API tokens),
//! so a Pokoin sign-in mirrors the seller's Pokoin stock in Card Rails. Each
//! sign-in replaces the previous sign-in grant; hand-made grants are untouched.

use base64::Engine;
use serde_json::Value as Json;
use sha2::{Digest, Sha256};

/// `^[A-Za-z0-9_-]{43}$` — base64url of 32 SHA-256 bytes, no padding.
pub const CODE_CHALLENGE_LEN: usize = 43;
/// `^[A-Za-z0-9_-]{16,128}$`.
pub const STATE_MIN_LEN: usize = 16;
pub const STATE_MAX_LEN: usize = 128;
/// How long a minted code may sit between the consent tap and the token call.
pub const CODE_TTL_SECONDS: i64 = 120;
/// Consent taps per uid per minute.
pub const AUTHORIZE_RATE_LIMIT: i64 = 10;
pub const AUTHORIZE_RATE_WINDOW_SECONDS: u64 = 60;

/// The app scheme the browser hands the code back to.
pub const REDIRECT_SCHEME: &str = "cardrails://auth/pokoin";

/// base64url without padding, the Firebase/`pending_signup` alphabet.
pub fn b64url() -> base64::engine::general_purpose::GeneralPurpose {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
}

/// Every character of `value` must be in the base64url alphabet.
fn is_base64url(value: &str) -> bool {
    value
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// `^[A-Za-z0-9_-]{43}$`: exactly [`CODE_CHALLENGE_LEN`] base64url characters.
pub fn is_valid_code_challenge(value: &str) -> bool {
    value.len() == CODE_CHALLENGE_LEN && is_base64url(value)
}

/// `^[A-Za-z0-9_-]{16,128}$`.
pub fn is_valid_state(value: &str) -> bool {
    (STATE_MIN_LEN..=STATE_MAX_LEN).contains(&value.len()) && is_base64url(value)
}

/// Only `S256` is spoken; `plain` is never accepted.
pub fn is_valid_code_challenge_method(value: &str) -> bool {
    value == "S256"
}

/// `base64url_nopad(sha256(code_verifier))` — the PKCE S256 challenge.
pub fn pkce_challenge(code_verifier: &str) -> String {
    b64url().encode(Sha256::digest(code_verifier.as_bytes()))
}

/// The one-time code: 32 random bytes, base64url without padding (43 chars).
pub fn new_code() -> String {
    let bytes: [u8; 32] = rand::random();
    b64url().encode(bytes)
}

/// `sha256(code)`, hex — the only form of a code that is ever stored.
pub fn code_hash(code: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(code.as_bytes());
    hex::encode(hasher.finalize())
}

/// Percent-encode exactly like `firebase::urlencode` (unreserved characters
/// stay literal), so `code`/`state` are safe inside the deep-link query.
fn urlencode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// `cardrails://auth/pokoin?code=<code>&state=<state>`.
pub fn redirect_url(code: &str, state: &str) -> String {
    format!(
        "{}?code={}&state={}",
        REDIRECT_SCHEME,
        urlencode(code),
        urlencode(state)
    )
}

/// `cardrails://auth/pokoin?error=access_denied&state=<state>`.
pub fn cancel_url(state: &str) -> String {
    format!("{}?error=access_denied&state={}", REDIRECT_SCHEME, urlencode(state))
}

// ---------------------------------------------------------------------------
// Silver membership answered to Card Rails
// ---------------------------------------------------------------------------

/// What `/api/cardrails-membership` says about a Pokoin account.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Membership {
    pub silver: bool,
    /// `users/{uid}.silverUntil` as epoch milliseconds, when set.
    pub silver_until_ms: Option<i64>,
    /// `users/{uid}.role`, lowercased (`""` when unset).
    pub role: String,
}

/// The site's Silver rule (`unlock-silver`, the extension download):
/// role `silver` or `admin`, or an unexpired `silverUntil`. A role of
/// `silver` with an expired `silverUntil` still counts, as on the site.
pub fn membership_from_profile(role: &str, silver_until_ms: Option<i64>, now_ms: i64) -> Membership {
    let role = role.trim().to_ascii_lowercase();
    let unexpired = silver_until_ms.map(|until| until > now_ms).unwrap_or(false);
    Membership {
        silver: role == "silver" || role == "admin" || unexpired,
        silver_until_ms,
        role,
    }
}

// ---------------------------------------------------------------------------
// Seller grant handed over with the identity
// ---------------------------------------------------------------------------

/// The `seller_api_grants` row a sign-in grant is stored as. These values
/// mirror `commerce::seller_api` (`CLIENT_CARDRAILS`, `SCOPE_CARDRAILS`,
/// `MAX_GRANTS`, `TOKEN_PREFIX`), which this crate cannot depend on.
pub const GRANT_CLIENT: &str = "cardrails";
pub const GRANT_SCOPE: &str = "cardrails:stock";
pub const GRANT_LABEL: &str = "Accedi con Pokoin";
pub const GRANT_TOKEN_PREFIX: &str = "pkn_";
pub const MAX_LIVE_GRANTS: i64 = 10;

/// A freshly minted grant: the token goes to Card Rails once, the rest is stored.
#[derive(Debug, Clone, PartialEq)]
pub struct NewSellerGrant {
    pub token_hash: String,
    pub token_prefix: String,
    /// The `{version, algorithm, iv, tag, ciphertext}` envelope of the shared secret.
    pub shared_secret: Json,
}

/// `CARDTRADER_TOKEN_ENCRYPTION_KEY` like `external::crypto::parse_encryption_key`:
/// 64 hex characters, base64, or 32 raw bytes.
fn grant_key(raw: &str) -> Option<Vec<u8>> {
    let value = raw.trim();
    if value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return hex::decode(value).ok();
    }
    if let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(value) {
        if decoded.len() == 32 {
            return Some(decoded);
        }
    }
    (value.len() == 32).then(|| value.as_bytes().to_vec())
}

/// The seller API's secret envelope (`external::crypto::encrypt_secret`), so
/// the connector's `connect` action reads it back like any other grant's.
pub fn seal_grant_secret(plaintext: &str, raw_key: &str) -> Option<Json> {
    use aes_gcm::aead::{Aead, KeyInit, Payload};
    use aes_gcm::{Aes256Gcm, Nonce};
    let key = grant_key(raw_key)?;
    let iv: [u8; 12] = rand::random();
    let cipher = Aes256Gcm::new_from_slice(&key).ok()?;
    let mut sealed = cipher
        .encrypt(Nonce::from_slice(&iv), Payload { msg: plaintext.as_bytes(), aad: &[] })
        .ok()?;
    let tag = sealed.split_off(sealed.len() - 16);
    let b64 = base64::engine::general_purpose::STANDARD;
    Some(serde_json::json!({
        "version": 1,
        "algorithm": "aes-256-gcm",
        "iv": b64.encode(iv),
        "tag": b64.encode(tag),
        "ciphertext": b64.encode(sealed),
    }))
}

/// `pkn_` + 32 random bytes base64url, and what the grants table keeps of it.
/// `None` when the encryption key is unusable.
pub fn new_seller_grant(raw_key: &str) -> Option<(String, NewSellerGrant)> {
    let token = format!("{GRANT_TOKEN_PREFIX}{}", b64url().encode(rand::random::<[u8; 32]>()));
    let secret = b64url().encode(rand::random::<[u8; 32]>());
    let grant = NewSellerGrant {
        token_hash: hex::encode(Sha256::digest(token.as_bytes())),
        token_prefix: token.chars().take(GRANT_TOKEN_PREFIX.len() + 6).collect(),
        shared_secret: seal_grant_secret(&secret, raw_key)?,
    };
    Some((token, grant))
}

// ---------------------------------------------------------------------------
// Code storage
// ---------------------------------------------------------------------------

/// A minted authorization code, ready to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewCardRailsCode {
    pub code_hash: String,
    pub uid: String,
    pub email: String,
    pub email_verified: bool,
    pub code_challenge: String,
    /// Absolute wall-clock deadline (now + [`CODE_TTL_SECONDS`] in production).
    pub expires_at: chrono::DateTime<chrono::Utc>,
}

/// A consumed record. `live` is false when the record was already past its
/// `expires_at` when consumed: the caller answers `invalid_grant` either way,
/// but the distinction keeps the single-use semantics explicit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsumedCardRailsCode {
    pub uid: String,
    pub email: String,
    pub email_verified: bool,
    pub code_challenge: String,
    pub live: bool,
}

/// The store shared by every API instance. Codes are single-use: `consume`
/// removes the record atomically, so a second caller always loses — even when
/// the first caller failed its PKCE check. Postgres in production
/// (`cardrails_auth_codes`, writer database), in-memory under test.
#[async_trait::async_trait]
pub trait CardRailsCodeStore: Send + Sync + 'static {
    async fn insert(&self, code: NewCardRailsCode) -> crate::error::Result<()>;
    async fn consume(&self, code_hash: &str)
        -> crate::error::Result<Option<ConsumedCardRailsCode>>;
    /// Revokes the seller's previous sign-in grant and stores `grant` in its
    /// place. `false` when the seller is at the live-grant limit.
    async fn replace_sign_in_grant(&self, uid: &str, grant: NewSellerGrant)
        -> crate::error::Result<bool>;
}

/// Postgres backing store. The consume statement is the whole contract: one
/// `DELETE … RETURNING` is atomic under concurrency and takes the expired row
/// with it, so single-use and expiry never race.
pub struct PostgresCardRailsCodeStore {
    db: crate::sql::MarketplaceDb,
}

impl PostgresCardRailsCodeStore {
    pub fn new(db: crate::sql::MarketplaceDb) -> Self {
        Self { db }
    }
}

#[async_trait::async_trait]
impl CardRailsCodeStore for PostgresCardRailsCodeStore {
    async fn insert(&self, code: NewCardRailsCode) -> crate::error::Result<()> {
        // Cheap hygiene: rows whose token step never came are swept once they
        // are an hour stale, so the table stays small without a timer job.
        self.db
            .query_json(
                "delete from cardrails_auth_codes where expires_at < now() - interval '1 hour'",
                &[],
            )
            .await?;
        self.db
            .query_json(
                "insert into cardrails_auth_codes \
                 (code_hash, firebase_uid, email, email_verified, code_challenge, created_at, expires_at) \
                 values ($1, $2, $3, $4, $5, now(), $6::timestamptz) \
                 on conflict (code_hash) do nothing",
                &[
                    crate::sql::SqlParam::Text(code.code_hash),
                    crate::sql::SqlParam::Text(code.uid),
                    crate::sql::SqlParam::Text(code.email),
                    crate::sql::SqlParam::Bool(code.email_verified),
                    crate::sql::SqlParam::Text(code.code_challenge),
                    crate::sql::SqlParam::Text(
                        code.expires_at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
                    ),
                ],
            )
            .await?;
        Ok(())
    }

    async fn consume(
        &self,
        code_hash: &str,
    ) -> crate::error::Result<Option<ConsumedCardRailsCode>> {
        let rows = self
            .db
            .query_json(
                "delete from cardrails_auth_codes where code_hash = $1 \
                 returning firebase_uid, email, email_verified, code_challenge, \
                 (expires_at > now()) as live",
                &[crate::sql::SqlParam::Text(code_hash.to_string())],
            )
            .await?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        Ok(Some(ConsumedCardRailsCode {
            uid: crate::sql::row_text(row, "firebase_uid"),
            email: crate::sql::row_text(row, "email"),
            email_verified: row.get("email_verified").and_then(Json::as_bool).unwrap_or(false),
            code_challenge: crate::sql::row_text(row, "code_challenge"),
            live: row.get("live").and_then(Json::as_bool).unwrap_or(false),
        }))
    }

    /// One statement: under the live-grant limit (hand-made grants only, the
    /// one being replaced does not count, and a token whose own day has passed
    /// holds no place either), the old sign-in grant is revoked
    /// (its undelivered webhooks dropped, as `revoke` does) and the new one
    /// inserted. At the limit nothing changes, so the old grant keeps working.
    ///
    /// The revoked grant's idempotency keys move to the new one (`moved`): they
    /// are the connector's record of which item became which listing, and a
    /// re-sign-in must not make it re-list or forget what it already listed.
    /// The keys of the grant that was live are the ones to move; a sign-in whose
    /// grant was already revoked elsewhere moves that one instead.
    async fn replace_sign_in_grant(
        &self,
        uid: &str,
        grant: NewSellerGrant,
    ) -> crate::error::Result<bool> {
        let rows = self
            .db
            .query_json(
                "with allowed as ( \
                   select count(*) < $8 as ok from public.seller_api_grants where seller_uid = $1 \
                   and revoked_at is null and (expires_at is null or expires_at > now()) \
                   and not (client = $2 and label = $3)), \
                 revoked as ( \
                   update public.seller_api_grants set revoked_at = now(), webhook_url = '' \
                   where seller_uid = $1 and client = $2 and label = $3 and revoked_at is null \
                   and (select ok from allowed) \
                   returning id), \
                 prior as ( \
                   select id from revoked \
                   union all \
                   (select g.id from public.seller_api_grants g \
                    where not exists (select 1 from revoked) \
                      and g.seller_uid = $1 and g.client = $2 and g.label = $3 and g.revoked_at is not null \
                      and (select ok from allowed) \
                    order by g.revoked_at desc limit 1)), \
                 dropped as ( \
                   delete from public.seller_webhook_deliveries \
                   where grant_id in (select id from revoked) and delivered_at is null), \
                 inserted as ( \
                   insert into public.seller_api_grants \
                     (seller_uid, client, label, scope, token_hash, token_prefix, shared_secret) \
                   select $1, $2, $3, $4, $5, $6, $7::jsonb where (select ok from allowed) \
                   returning id), \
                 moved as ( \
                   update public.seller_api_listing_keys set grant_id = (select id from inserted) \
                   where grant_id = (select id from prior limit 1) and exists (select 1 from inserted) \
                   returning 1) \
                 select id::text as id from inserted",
                &[
                    crate::sql::SqlParam::Text(uid.to_string()),
                    crate::sql::SqlParam::Text(GRANT_CLIENT.into()),
                    crate::sql::SqlParam::Text(GRANT_LABEL.into()),
                    crate::sql::SqlParam::Text(GRANT_SCOPE.into()),
                    crate::sql::SqlParam::Text(grant.token_hash),
                    crate::sql::SqlParam::Text(grant.token_prefix),
                    crate::sql::SqlParam::Text(grant.shared_secret.to_string()),
                    crate::sql::SqlParam::Int(MAX_LIVE_GRANTS),
                ],
            )
            .await?;
        Ok(!rows.is_empty())
    }
}

/// In-process store for tests: same single-use/expiry contract, no database.
#[derive(Default)]
pub struct MemoryCardRailsCodeStore {
    codes: std::sync::Mutex<std::collections::HashMap<String, NewCardRailsCode>>,
    /// The live sign-in grant per uid.
    grants: std::sync::Mutex<std::collections::HashMap<String, NewSellerGrant>>,
}

impl MemoryCardRailsCodeStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.codes.lock().expect("code map").len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The live sign-in grant of `uid`, if one was issued.
    pub fn sign_in_grant(&self, uid: &str) -> Option<NewSellerGrant> {
        self.grants.lock().expect("grant map").get(uid).cloned()
    }
}

#[async_trait::async_trait]
impl CardRailsCodeStore for MemoryCardRailsCodeStore {
    async fn insert(&self, code: NewCardRailsCode) -> crate::error::Result<()> {
        self.codes
            .lock()
            .expect("code map")
            .insert(code.code_hash.clone(), code);
        Ok(())
    }

    async fn consume(
        &self,
        code_hash: &str,
    ) -> crate::error::Result<Option<ConsumedCardRailsCode>> {
        let Some(code) = self.codes.lock().expect("code map").remove(code_hash) else {
            return Ok(None);
        };
        Ok(Some(ConsumedCardRailsCode {
            uid: code.uid,
            email: code.email,
            email_verified: code.email_verified,
            code_challenge: code.code_challenge,
            live: chrono::Utc::now() < code.expires_at,
        }))
    }

    async fn replace_sign_in_grant(
        &self,
        uid: &str,
        grant: NewSellerGrant,
    ) -> crate::error::Result<bool> {
        self.grants.lock().expect("grant map").insert(uid.to_string(), grant);
        Ok(true)
    }
}
