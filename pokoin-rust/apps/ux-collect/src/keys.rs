//! Keyed hashes for every identifying value that leaves the database or the
//! Cloudflare API. HMAC-SHA256 truncated to 16 hex characters: 64 bits is far
//! past what a week of visitors needs, and a short key keeps the CSVs readable.

use hmac::{Hmac, Mac};
use sha2::Sha256;

use crate::salt::Salt;

pub const KEY_CHARS: usize = 16;
pub const USER_PREFIX: &str = "u_";

fn key(salt: &Salt, value: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(&salt.0).expect("HMAC takes a key of any length");
    mac.update(value.as_bytes());
    hex::encode(mac.finalize().into_bytes())[..KEY_CHARS].to_string()
}

/// The visitor key that replaces a Cloudflare `clientIP`. An IPv6 address is keyed on its
/// /64: the interface identifier below it rotates, so the whole address would name a new
/// visitor every day while the prefix is the same connection.
pub fn visitor_key(salt: &Salt, ip: &str) -> String {
    key(salt, &network_of(ip))
}

fn network_of(ip: &str) -> String {
    let trimmed = ip.trim();
    match trimmed.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V6(six)) => {
            let mut bytes = six.octets();
            bytes[8..].fill(0);
            std::net::Ipv6Addr::from(bytes).to_string()
        }
        Ok(parsed) => parsed.to_string(),
        Err(_) => trimmed.to_string(),
    }
}

/// A value that is already one of this tool's account keys: the prefix plus exactly the
/// hex this crate writes. Anything else is raw and gets keyed.
pub fn is_keyed(text: &str) -> bool {
    let Some(rest) = text.strip_prefix(USER_PREFIX) else {
        return false;
    };
    rest.len() == KEY_CHARS
        && rest
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

/// The account key that replaces a uid column. `None` stays `None`: hashing an
/// absent uid would invent one anonymous customer out of every unknown row.
pub fn user_key(salt: &Salt, uid: &str) -> String {
    format!("{USER_PREFIX}{}", key(salt, uid))
}
