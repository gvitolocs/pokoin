//! Silver membership: the one rule the website assistant checks.
//!
//! An account is Silver when it is an admin — by the same `users/{uid}` fields
//! the website reads — or when `users/{uid}.silverUntil` lies in the future. A
//! `role` of `silver` grants nothing on its own, and a missing user document is
//! not Silver.

use crate::firestore::{Document, Value};

/// `users/{uid}.silverUntil` as epoch milliseconds, mirroring the website's
/// `readDate`: a Firestore timestamp; a string (RFC 3339, a bare
/// `YYYY-MM-DDTHH:MM:SS`, or a bare `YYYY-MM-DD`, all read as UTC); a map with a
/// numeric `seconds`; or a finite number in range. `None` for anything the
/// website would not read as a date.
pub fn silver_until_ms(doc: &Document) -> Option<i64> {
    match doc.get("silverUntil") {
        Some(Value::Timestamp(time)) => Some(time.timestamp_millis()),
        Some(Value::String(text)) => read_silver_string(&text),
        Some(Value::Map(fields)) => fields
            .get("seconds")
            .and_then(Value::as_i64)
            .and_then(|seconds| seconds.checked_mul(1000))
            .and_then(in_chrono_range),
        Some(Value::Integer(millis)) => in_chrono_range(millis),
        Some(Value::Double(value)) if value.is_finite() => in_chrono_range(value as i64),
        _ => None,
    }
}

/// Reads a date string as `new Date(value)` would: an RFC 3339 offset, a bare
/// `YYYY-MM-DDTHH:MM:SS`, or a bare date, each taken as UTC.
fn read_silver_string(text: &str) -> Option<i64> {
    if let Ok(time) = chrono::DateTime::parse_from_rfc3339(text) {
        return Some(time.timestamp_millis());
    }
    if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f") {
        return Some(naive.and_utc().timestamp_millis());
    }
    chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .map(|naive| naive.and_utc().timestamp_millis())
}

/// The milliseconds only when chrono can render them as a date, so an absurd
/// number never registers as a future expiry.
fn in_chrono_range(millis: i64) -> Option<i64> {
    chrono::DateTime::from_timestamp_millis(millis).map(|_| millis)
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
    fn date_only_string_reads_as_midnight_utc() {
        let profile = doc(json!({ "silverUntil": { "stringValue": "2027-01-01" } }));
        let expected = chrono::NaiveDate::from_ymd_opt(2027, 1, 1)
            .expect("valid")
            .and_hms_opt(0, 0, 0)
            .expect("midnight")
            .and_utc()
            .timestamp_millis();
        assert_eq!(silver_until_ms(&profile), Some(expected));
    }

    #[test]
    fn offsetless_date_time_reads_as_utc() {
        let profile = doc(json!({ "silverUntil": { "stringValue": "2027-01-01T00:00:00" } }));
        let expected = chrono::NaiveDate::from_ymd_opt(2027, 1, 1)
            .expect("valid")
            .and_hms_opt(0, 0, 0)
            .expect("midnight")
            .and_utc()
            .timestamp_millis();
        assert_eq!(silver_until_ms(&profile), Some(expected));
    }

    #[test]
    fn seconds_map_reads_as_milliseconds() {
        let profile = doc(json!({ "silverUntil": { "mapValue": { "fields": {
            "seconds": { "integerValue": "1767225600" },
            "nanoseconds": { "integerValue": "500000000" },
        } } } }));
        assert_eq!(silver_until_ms(&profile), Some(1_767_225_600_000));
    }

    #[test]
    fn in_range_number_reads_as_milliseconds() {
        let until = now_ms() + DAY_MS;
        let profile = doc(json!({ "silverUntil": { "integerValue": until.to_string() } }));
        assert_eq!(silver_until_ms(&profile), Some(until));
    }

    #[test]
    fn huge_double_is_not_a_date() {
        let profile = doc(json!({ "silverUntil": { "doubleValue": 1e16 } }));
        assert_eq!(silver_until_ms(&profile), None);
        assert!(!is_silver_member(Some(&profile), now_ms()));
    }

    #[test]
    fn non_finite_double_is_not_a_date() {
        let profile = doc(json!({ "silverUntil": { "doubleValue": "NaN" } }));
        assert_eq!(silver_until_ms(&profile), None);
        assert!(!is_silver_member(Some(&profile), now_ms()));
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
