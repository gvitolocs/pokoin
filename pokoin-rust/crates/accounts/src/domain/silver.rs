//! Silver membership: the one rule the website assistant checks.
//!
//! An account is Silver when it is an admin — by the same `users/{uid}` fields
//! the website reads — or when `users/{uid}.silverUntil` lies in the future. A
//! `role` of `silver` grants nothing on its own, and a missing user document is
//! not Silver.

use crate::firestore::Document;

/// `users/{uid}.silverUntil` as epoch milliseconds. The field is stored as a
/// Firestore timestamp or an RFC 3339 string; `None` when it is absent or is
/// neither of those forms.
pub fn silver_until_ms(doc: &Document) -> Option<i64> {
    doc.get_timestamp_millis("silverUntil").or_else(|| {
        chrono::DateTime::parse_from_rfc3339(&doc.get_str("silverUntil"))
            .ok()
            .map(|time| time.timestamp_millis())
    })
}

/// The admin fields: `admin`/`isAdmin` true, `role` equal to `admin` after trim
/// and lowercase, or the `roles` array holding `admin` case-insensitively.
pub fn is_admin_profile(doc: &Document) -> bool {
    if doc.get_bool("admin").unwrap_or(false) || doc.get_bool("isAdmin").unwrap_or(false) {
        return true;
    }
    if doc.get_str("role").trim().eq_ignore_ascii_case("admin") {
        return true;
    }
    doc.get("roles")
        .and_then(|roles| roles.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .any(|entry| {
            entry
                .as_str()
                .is_some_and(|role| role.eq_ignore_ascii_case("admin"))
        })
}

/// The Silver rule over plain values: an admin, or a `silverUntil` strictly
/// after `now_ms`.
pub fn silver_member(admin: bool, silver_until_ms: Option<i64>, now_ms: i64) -> bool {
    admin || silver_until_ms.is_some_and(|until| until > now_ms)
}

/// Whether `users/{uid}` is a Silver member at `now_ms`. A missing document is
/// not Silver.
pub fn is_silver_member(doc: Option<&Document>, now_ms: i64) -> bool {
    doc.is_some_and(|doc| silver_member(is_admin_profile(doc), silver_until_ms(doc), now_ms))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value as Json};

    const DAY_MS: i64 = 86_400_000;

    fn now_ms() -> i64 {
        chrono::Utc::now().timestamp_millis()
    }

    fn rfc3339(millis: i64) -> String {
        chrono::DateTime::from_timestamp_millis(millis)
            .expect("in range")
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    }

    fn doc(fields: Json) -> Document {
        Document {
            fields: Some(fields.as_object().cloned().unwrap_or_default()),
            ..Default::default()
        }
    }

    #[test]
    fn admin_flag_grants_silver() {
        let profile = doc(json!({ "admin": { "booleanValue": true } }));
        assert!(is_admin_profile(&profile));
        assert!(is_silver_member(Some(&profile), now_ms()));
    }

    #[test]
    fn is_admin_camel_field_grants_silver() {
        let profile = doc(json!({ "isAdmin": { "booleanValue": true } }));
        assert!(is_admin_profile(&profile));
        assert!(is_silver_member(Some(&profile), now_ms()));
    }

    #[test]
    fn role_admin_grants_silver_after_trim_and_lowercase() {
        let profile = doc(json!({ "role": { "stringValue": "  ADMIN " } }));
        assert!(is_admin_profile(&profile));
        assert!(is_silver_member(Some(&profile), now_ms()));
    }

    #[test]
    fn roles_holding_admin_grants_silver_case_insensitively() {
        let profile = doc(json!({ "roles": { "arrayValue": { "values": [
            { "stringValue": "seller" },
            { "stringValue": "Admin" },
        ] } } }));
        assert!(is_admin_profile(&profile));
        assert!(is_silver_member(Some(&profile), now_ms()));
    }

    #[test]
    fn false_flags_and_other_roles_are_not_admin() {
        let profile = doc(json!({
            "admin": { "booleanValue": false },
            "isAdmin": { "booleanValue": false },
            "role": { "stringValue": "seller" },
            "roles": { "arrayValue": { "values": [{ "stringValue": "seller" }] } },
        }));
        assert!(!is_admin_profile(&profile));
        assert!(!is_silver_member(Some(&profile), now_ms()));
    }

    #[test]
    fn admin_flags_take_precedence_over_a_plain_role() {
        let profile = doc(json!({
            "admin": { "booleanValue": true },
            "role": { "stringValue": "seller" },
        }));
        assert!(is_admin_profile(&profile));
    }

    #[test]
    fn future_silver_until_as_timestamp_grants_silver() {
        let until = now_ms() + DAY_MS;
        let profile = doc(json!({ "silverUntil": { "timestampValue": rfc3339(until) } }));
        assert_eq!(silver_until_ms(&profile), Some(until));
        assert!(is_silver_member(Some(&profile), now_ms()));
    }

    #[test]
    fn future_silver_until_as_rfc3339_string_grants_silver() {
        let until = now_ms() + DAY_MS;
        let profile = doc(json!({ "silverUntil": { "stringValue": rfc3339(until) } }));
        assert_eq!(silver_until_ms(&profile), Some(until));
        assert!(is_silver_member(Some(&profile), now_ms()));
    }

    #[test]
    fn past_silver_until_grants_nothing() {
        let profile = doc(json!({
            "silverUntil": { "timestampValue": rfc3339(now_ms() - DAY_MS) },
        }));
        assert!(!is_silver_member(Some(&profile), now_ms()));
    }

    #[test]
    fn absent_silver_until_grants_nothing() {
        let profile = doc(json!({ "username": { "stringValue": "someone" } }));
        assert_eq!(silver_until_ms(&profile), None);
        assert!(!is_silver_member(Some(&profile), now_ms()));
    }

    #[test]
    fn unparseable_silver_until_grants_nothing() {
        let profile = doc(json!({ "silverUntil": { "stringValue": "not-a-date" } }));
        assert_eq!(silver_until_ms(&profile), None);
        assert!(!is_silver_member(Some(&profile), now_ms()));
    }

    #[test]
    fn role_silver_without_a_date_grants_nothing() {
        let profile = doc(json!({ "role": { "stringValue": "silver" } }));
        assert!(!is_admin_profile(&profile));
        assert!(!is_silver_member(Some(&profile), now_ms()));
    }

    #[test]
    fn role_silver_with_a_past_date_grants_nothing() {
        let profile = doc(json!({
            "role": { "stringValue": "silver" },
            "silverUntil": { "timestampValue": rfc3339(now_ms() - DAY_MS) },
        }));
        assert!(!is_silver_member(Some(&profile), now_ms()));
    }

    #[test]
    fn missing_document_is_not_silver() {
        assert!(!is_silver_member(None, now_ms()));
    }

    #[test]
    fn decision_is_strictly_future() {
        let now = 1_700_000_000_000;
        assert!(!silver_member(false, None, now));
        assert!(!silver_member(false, Some(now), now));
        assert!(silver_member(false, Some(now + 1), now));
        assert!(!silver_member(false, Some(now - 1), now));
    }

    #[test]
    fn admin_is_silver_without_a_date_or_with_a_past_one() {
        let now = 1_700_000_000_000;
        assert!(silver_member(true, None, now));
        assert!(silver_member(true, Some(now - 1), now));
    }
}
