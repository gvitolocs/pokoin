//! `GET /api/deck-cards?game=<id>` — the deck builder's card list of one game, as `job deck-card-facts`
//! packed and stored it (`public.deck_card_lists`): one primary-key read, nothing built or kept here.
//! The body is always `c1v2`; `market/src/decks/deck-pack.js` reads it.

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::Response;
use pokoin_api_common::{game, http, RouteState};
use serde_json::json;
use sqlx::PgPool;

use super::util;

/// Lists change once a night. A returning visitor gets the stored copy at once and the browser asks again
/// behind it, which costs a 304 when nothing changed.
const CACHE_CONTROL: &str = "public, max-age=3600, s-maxage=3600, stale-while-revalidate=604800";
/// A game without a list yet.
const EMPTY_CACHE_CONTROL: &str = "public, max-age=60, s-maxage=120";
const JSON: &str = "application/json; charset=utf-8";

/// The stored version, and the body unless the client named that version.
const LIST_SQL: &str = "
  select version, case when version = any($2::text[]) then null else body end
  from public.deck_card_lists
  where game_id = $1";

pub async fn handler(
    State(state): State<RouteState>,
    method: Method,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if method != Method::GET {
        return util::method_not_allowed("GET");
    }
    let query = http::Query::from_uri(&uri);
    let game_id = game::normalize_ingest_game(query.search_param("game").unwrap_or("").trim());
    if game_id.is_empty() {
        return http::json(StatusCode::NOT_FOUND, json!({ "error": "Unknown game." }));
    }
    match read_list(state.api.read(), &game_id, &known_versions(&headers)).await {
        Ok(Some((version, body))) => respond(&headers, &version, body),
        Ok(None) => empty(&game_id),
        Err(error) => util::db_error("deck-cards", &error, "Deck cards lookup failed."),
    }
}

async fn read_list(
    pool: &PgPool,
    game_id: &str,
    known: &[String],
) -> Result<Option<(String, Option<Vec<u8>>)>, sqlx::Error> {
    sqlx::query_as(LIST_SQL)
        .bind(game_id)
        .bind(known)
        .fetch_optional(pool)
        .await
}

fn respond(headers: &HeaderMap, version: &str, body: Option<Vec<u8>>) -> Response {
    let Some(packed) = body else {
        return reply(StatusCode::NOT_MODIFIED, version, Body::empty(), false);
    };
    if http::accepts_coding(headers, "br") {
        return reply(StatusCode::OK, version, Body::from(packed), true);
    }
    // No browser of today; a plain client gets the same document unpacked.
    let mut plain = Vec::new();
    if let Err(error) = brotli::BrotliDecompress(&mut packed.as_slice(), &mut plain) {
        tracing::error!(%error, "deck-cards: the stored list does not unpack");
        return http::json(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "error": "Deck cards lookup failed." }),
        );
    }
    reply(StatusCode::OK, version, Body::from(plain), false)
}

fn reply(status: StatusCode, version: &str, body: Body, brotli: bool) -> Response {
    let tag = format!("\"dc.{version}{}\"", if brotli { ".br" } else { "" });
    let mut headers = http::READ_CORS.to_vec();
    headers.extend([
        ("cache-control", CACHE_CONTROL),
        ("etag", tag.as_str()),
        ("x-pokoin-format", "c1v2"),
    ]);
    if brotli {
        headers.push(("content-encoding", "br"));
    }
    let mut response = http::raw(status, JSON, body, &headers);
    response
        .headers_mut()
        .append(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    response
}

fn empty(game_id: &str) -> Response {
    let mut headers = http::READ_CORS.to_vec();
    headers.push(("cache-control", EMPTY_CACHE_CONTROL));
    let body = json!({ "game": game_id, "version": "", "count": 0, "cards": [] });
    http::raw(StatusCode::OK, JSON, Body::from(body.to_string()), &headers)
}

/// The versions named in `If-None-Match`, whatever coding they were sent in (`W/` is added on the way).
fn known_versions(headers: &HeaderMap) -> Vec<String> {
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .filter_map(|tag| {
            let tag = tag.trim().trim_start_matches("W/").trim_matches('"');
            let version = tag.strip_prefix("dc.")?;
            Some(version.trim_end_matches(".br").to_owned())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;
    use sqlx::postgres::PgPoolOptions;

    const DOCUMENT: &str = r#"{"c1":1,"dict":"2","b":{"game":"pokemon","version":"abc"},"t":[]}"#;

    fn packed() -> Vec<u8> {
        let mut out = Vec::new();
        let params = brotli::enc::BrotliEncoderParams::default();
        brotli::BrotliCompress(&mut DOCUMENT.as_bytes(), &mut out, &params).expect("compress");
        out
    }

    fn headers(name: header::HeaderName, value: &str) -> HeaderMap {
        HeaderMap::from_iter([(name, value.parse().expect("header"))])
    }

    fn text<'a>(response: &'a Response, name: &str) -> Option<&'a str> {
        response.headers().get(name).and_then(|v| v.to_str().ok())
    }

    async fn bytes(response: Response) -> Vec<u8> {
        let body = response.into_body().collect().await.expect("body");
        body.to_bytes().to_vec()
    }

    #[tokio::test]
    async fn sends_the_stored_bytes_and_unpacks_them_for_a_client_without_brotli() {
        let br = respond(
            &headers(header::ACCEPT_ENCODING, "gzip, br"),
            "abc",
            Some(packed()),
        );
        assert_eq!(text(&br, "content-encoding"), Some("br"));
        assert_eq!(text(&br, "etag"), Some("\"dc.abc.br\""));
        assert_eq!(text(&br, "cache-control"), Some(CACHE_CONTROL));
        let vary: Vec<_> = br.headers().get_all("vary").iter().collect();
        assert!(vary.iter().any(|v| *v == "Accept-Encoding"), "{vary:?}");
        assert_eq!(bytes(br).await, packed());

        let plain = respond(&HeaderMap::new(), "abc", Some(packed()));
        assert_eq!(text(&plain, "content-encoding"), None);
        assert_eq!(text(&plain, "etag"), Some("\"dc.abc\""));
        assert_eq!(bytes(plain).await, DOCUMENT.as_bytes());

        let broken = respond(&HeaderMap::new(), "abc", Some(vec![1, 2, 3]));
        assert_eq!(broken.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[test]
    fn reads_the_versions_a_client_has() {
        let sent = headers(
            header::IF_NONE_MATCH,
            "W/\"dc.abc.br\", \"dc.def\", \"other\", *",
        );
        assert_eq!(known_versions(&sent), ["abc", "def"]);
        assert!(known_versions(&HeaderMap::new()).is_empty());
    }

    #[tokio::test]
    async fn endpoint_reads_one_row_and_answers_304_empty_and_404() {
        let Ok(url) = std::env::var("POKOIN_TEST_DATABASE_URL") else {
            eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
            return;
        };
        let pool = PgPoolOptions::new()
            .max_connections(2)
            .connect(&url)
            .await
            .expect("connect test db");
        for sql in [
            "drop table if exists public.deck_card_lists",
            "create table public.deck_card_lists (
               game_id text primary key, version text not null, printings integer not null,
               cards integer not null, body bytea not null, built_at timestamptz not null default now())",
        ] {
            sqlx::query(sql).execute(&pool).await.expect("table");
        }
        sqlx::query("insert into public.deck_card_lists values ('pokemon', 'abc', 1, 1, $1)")
            .bind(packed())
            .execute(&pool)
            .await
            .expect("seed");

        let api = pokoin_api_common::ApiState::new(pool.clone(), pool.clone(), None, 2);
        let state = RouteState::new(api, pokoin_accounts::DomainState::from_env());
        let get = |path: &str, headers: HeaderMap| {
            handler(
                State(state.clone()),
                Method::GET,
                headers,
                path.parse().expect("uri"),
            )
        };

        let unknown = get("/api/deck-cards?game=not_a_game", HeaderMap::new()).await;
        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);

        let none = get("/api/deck-cards?game=lorcana", HeaderMap::new()).await;
        assert_eq!(none.status(), StatusCode::OK);
        assert_eq!(text(&none, "cache-control"), Some(EMPTY_CACHE_CONTROL));
        let none: serde_json::Value = serde_json::from_slice(&bytes(none).await).expect("json");
        assert_eq!(none["cards"], json!([]));

        let path = "/api/deck-cards?game=pokemon";
        let list = get(path, headers(header::ACCEPT_ENCODING, "br")).await;
        assert_eq!(list.status(), StatusCode::OK);
        let tag = text(&list, "etag").expect("etag").to_owned();
        assert_eq!(bytes(list).await, packed());

        let same = get(path, headers(header::IF_NONE_MATCH, &tag)).await;
        assert_eq!(same.status(), StatusCode::NOT_MODIFIED);
        assert!(bytes(same).await.is_empty());
        let other = get(path, headers(header::IF_NONE_MATCH, "\"dc.old.br\"")).await;
        assert_eq!(other.status(), StatusCode::OK);
    }
}
