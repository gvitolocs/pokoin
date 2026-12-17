//! Port of `_artist_summary.js` — the `marketplace_artist_summary` rollup
//! read used by the artist index.

use serde_json::{json, Value};
use sqlx::PgPool;

use super::js;

/// `READ_SQL` — verbatim.
pub const READ_SQL: &str = "
select
  s.normalized_artist,
  s.artist,
  s.illustrator,
  s.artist_slug,
  s.artist_card_count,
  s.visible_card_count,
  s.profile_display_name,
  s.profile_image_url,
  s.image_url,
  s.cover_name,
  s.art_shade,
  coalesce(v.expansion_name, '') as cover_set,
  coalesce(v.expansion_number, '') as cover_number,
  coalesce(nullif(l.layout, ''), nullif(c.art_layout, ''), '') as art_layout
from public.marketplace_artist_summary s
left join lateral (
  select nullif(substring(s.image_url from '/([0-9]+)_'), '')::bigint as ct_id
) cid on true
left join lateral (
  select expansion_name, expansion_number, card_id
  from public.marketplace_card_versions
  where ct_id = cid.ct_id
  limit 1
) v on true
left join public.marketplace_leftover_art_layouts l
  on l.ct_id = cid.ct_id
left join public.marketplace_search_candidates c
  on c.card_id = v.card_id
order by s.artist_card_count desc, s.artist asc, s.artist_slug asc
limit $1
";

/// `readArtistSummary(query, limit)` — `None` when the table does not exist
/// yet (`42P01`), the raw rows otherwise.
pub async fn read_artist_summary(
    pool: &PgPool,
    limit: i64,
) -> Result<Option<Vec<Value>>, sqlx::Error> {
    match super::sql_json::rows_json(pool, READ_SQL, &[super::sql_json::SqlBind::Int(limit)]).await
    {
        Ok(rows) => Ok(if rows.is_empty() { None } else { Some(rows) }),
        Err(error) => {
            if is_undefined_table(&error) {
                Ok(None)
            } else {
                Err(error)
            }
        }
    }
}

fn is_undefined_table(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .and_then(|db| db.code())
        .map(|code| code == "42P01")
        .unwrap_or(false)
}

/// `summaryRow(row)` — the public artist summary shape.
pub fn summary_row(row: &Value) -> Value {
    json!({
        "artist": js_or(row, "artist", "illustrator"),
        "illustrator": js_str(row, "illustrator"),
        "slug": js_str(row, "artist_slug"),
        "cardCount": number_or_zero(js::get(row, "artist_card_count")),
        "visibleCardCount": number_or_zero(js::get(row, "visible_card_count")),
        "displayName": js_or_first(row, &["profile_display_name", "artist"]),
        "profileImageUrl": js_str(row, "profile_image_url"),
        "imageUrl": js_str(row, "image_url"),
        "coverName": js_str(row, "cover_name"),
        "coverSet": js_str(row, "cover_set"),
        "coverNumber": js_str(row, "cover_number"),
        "artLayout": js_str(row, "art_layout"),
        "artShade": js_str(row, "art_shade"),
    })
}

fn js_str(row: &Value, key: &str) -> String {
    js::string_or_empty(js::get(row, key))
}

fn js_or(row: &Value, primary: &str, fallback: &str) -> String {
    let primary = js::get(row, primary);
    if js::truthy(primary) {
        return js::string_or_empty(primary);
    }
    js::string_or_empty(js::get(row, fallback))
}

fn js_or_first(row: &Value, keys: &[&str]) -> String {
    for key in keys {
        let value = js::get(row, key);
        if js::truthy(value) {
            return js::string_or_empty(value);
        }
    }
    String::new()
}

fn number_or_zero(value: Option<&Value>) -> Value {
    let n = js::number(value);
    super::js::js_json_number(if n.is_finite() { n } else { 0.0 })
}
