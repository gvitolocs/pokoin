use crate::{
    error::{header_value, ApiError, ApiResult},
    routes::util::query_first,
    state::DomainState,
};
use axum::http::{HeaderMap, Method, Uri};
use serde_json::{json, Value};
use sqlx::{
    postgres::{PgConnectOptions, PgPoolOptions, PgSslMode},
    PgPool,
};
use std::{collections::HashSet, time::Duration};
fn text(v: &Value) -> String {
    match v {
        Value::String(v) => v.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}
fn num(v: &Value) -> f64 {
    match v {
        Value::Null => 0.0,
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => {
            if s.trim().is_empty() {
                0.0
            } else {
                s.trim().parse().unwrap_or(f64::NAN)
            }
        }
        Value::Bool(b) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        _ => f64::NAN,
    }
}
fn id(v: &Value) -> Option<i64> {
    let n = num(v);
    if n.is_finite() && n > 0.0 && n.fract() == 0.0 && n <= 9_007_199_254_740_991.0 {
        Some(n as i64)
    } else {
        None
    }
}
fn env(key: &str) -> String {
    std::env::var(key).unwrap_or_default()
}
fn coded(status: u16, msg: impl Into<String>, code: &str) -> ApiError {
    ApiError::new(status, msg).with_code(code)
}
pub fn service_guard() -> ApiResult<()> {
    if env("POKOIN_API_SERVICE_NAME") == "pokoin-oracle-api" {
        Err(coded(404,"Pokemon public API stays on the Pi. Game ingest is cardtrader-game-ingest-api on Oracle.","POKEMON_STAYS_ON_PI"))
    } else {
        Ok(())
    }
}
fn compact(value: &str) -> String {
    let mut out = String::new();
    let mut sep = false;
    for c in value.trim().to_lowercase().replace(['\'', '’'], "").chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            sep = false;
        } else if !sep && !out.is_empty() {
            out.push('_');
            sep = true;
        }
    }
    out.trim_matches('_').into()
}
pub fn pokemon(v: &str) -> bool {
    ["pokemon", "poke", "pokémon", "default"].contains(&v.trim().to_lowercase().as_str())
        || ["pokemon", "poke", "default"].contains(&compact(v).as_str())
}
fn games() -> Vec<Value> {
    let mut rows: Vec<Value> =
        serde_json::from_str(include_str!("ingest_games.json")).unwrap_or_default();
    rows.sort_by(|a, b| {
        a["cardtraderGameId"]
            .as_i64()
            .unwrap_or(i64::MAX)
            .cmp(&b["cardtraderGameId"].as_i64().unwrap_or(i64::MAX))
            .then_with(|| text(&a["id"]).cmp(&text(&b["id"])))
    });
    rows
}
pub fn game(v: &str) -> Option<Value> {
    let token = compact(v);
    games().into_iter().find(|g| {
        compact(&text(&g["id"])) == token
            || compact(&text(&g["slug"])) == token
            || g["aliases"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|a| compact(&text(a)) == token)
    })
}
fn scoped() -> Option<String> {
    let raw = env("CARDTRADER_INGEST_GAME");
    if pokemon(&raw) {
        Some("pokemon".into())
    } else {
        game(&raw).map(|g| text(&g["id"]))
    }
}
fn pin(id: &str) -> ApiResult<()> {
    if let Some(scope) = scoped() {
        if !id.is_empty() && scope != id {
            return Err(coded(
                404,
                format!("This ingest process is pinned to {scope}."),
                "INGEST_GAME_PINNED",
            ));
        }
    }
    Ok(())
}
fn equal(a: &str, b: &str) -> bool {
    !a.is_empty()
        && a.len() == b.len()
        && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}
pub fn authorize(headers: &HeaderMap) -> ApiResult<()> {
    let secrets: Vec<_> = [
        "CARDTRADER_INGEST_SECRET",
        "CARDTRADER_DAILY_LISTINGS_SECRET",
        "CARDTRADER_DAILY_REFRESH_SECRET",
        "CRON_SECRET",
    ]
    .iter()
    .map(|n| env(n).trim().to_string())
    .filter(|v| !v.is_empty())
    .collect();
    if secrets.is_empty() {
        return Err(coded(
            503,
            "CardTrader ingest secret is not configured.",
            "CARDTRADER_INGEST_SECRET_MISSING",
        ));
    }
    let custom = header_value(headers, "x-cardtrader-ingest-secret");
    let auth = header_value(headers, "authorization");
    let supplied = if !custom.trim().is_empty() {
        custom.trim()
    } else if auth.to_lowercase().starts_with("bearer ") {
        auth.get(7..).unwrap_or("").trim()
    } else {
        ""
    };
    if secrets.iter().any(|s| equal(supplied, s)) {
        Ok(())
    } else {
        Err(coded(
            401,
            "CardTrader ingest access denied.",
            "CARDTRADER_INGEST_DENIED",
        ))
    }
}
pub fn database_url(g: &Value) -> String {
    let explicit = env(&text(&g["databaseUrlEnv"]));
    let raw = if !explicit.is_empty() {
        explicit
    } else {
        match url::Url::parse(&{
            let w = env("MARKETPLACE_WRITER_DATABASE_URL");
            if w.is_empty() {
                env("MARKETPLACE_DATABASE_URL")
            } else {
                w
            }
        }) {
            Ok(mut u) => {
                u.set_path(&format!("/{}", text(&g["database"])));
                u.to_string()
            }
            Err(_) => String::new(),
        }
    };
    if env("MARKETPLACE_DATABASE_SSL_VERIFY") == "1" {
        return raw;
    }
    if let Ok(mut u) = url::Url::parse(&raw) {
        let pairs = u
            .query_pairs()
            .filter(|(k, _)| !k.eq_ignore_ascii_case("sslmode"))
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect::<Vec<_>>();
        u.set_query(None);
        if !pairs.is_empty() {
            u.query_pairs_mut().extend_pairs(pairs);
        }
        u.to_string()
    } else {
        raw
    }
}
fn public_game(g: &Value) -> Value {
    let per = env(&format!("{}_INGEST_PORT", text(&g["id"]).to_uppercase()));
    let port = if per.is_empty() {
        g["cardtraderGameId"]
            .as_i64()
            .map(|n| json!(18100 + n))
            .unwrap_or(Value::Null)
    } else {
        let n = num(&json!(per));
        if n.is_finite() {
            json!(n)
        } else {
            Value::Null
        }
    };
    let mut out = json!({"apiPath":format!("/api/ingest/{}",text(&g["slug"])),"listenPort":port,"writer":"nespc-15t","images":"15t-objects","pokemon":false});
    for key in [
        "id",
        "slug",
        "displayName",
        "cardtraderGameId",
        "database",
        "databaseUrlEnv",
        "schema",
        "table",
        "cdnKeyPrefix",
    ] {
        out[key] = g[key].clone();
    }
    out
}
fn sql_error(e: sqlx::Error) -> ApiError {
    let code = e
        .as_database_error()
        .and_then(|e| e.code())
        .map(|c| c.into_owned());
    let mut err = ApiError::new(500, e.to_string());
    err.code = code;
    err
}
async fn pool(g: &Value, n: usize, timeout: u64) -> ApiResult<Option<PgPool>> {
    let raw = database_url(g);
    if raw.is_empty() {
        return Ok(None);
    }
    let opts: PgConnectOptions = raw
        .parse()
        .map_err(|e| ApiError::new(500, format!("{e}")))?;
    let off = env("MARKETPLACE_DATABASE_SSL") == "0"
        || raw.contains("sslmode=disable")
        || env(&format!("{}_SSL", text(&g["databaseUrlEnv"]))) == "0";
    let opts = opts.ssl_mode(if off {
        PgSslMode::Disable
    } else if env(&format!("{}_SSL_VERIFY", text(&g["databaseUrlEnv"]))) == "1" {
        PgSslMode::VerifyFull
    } else {
        PgSslMode::Require
    });
    PgPoolOptions::new()
        .max_connections(n.clamp(4, 20) as u32)
        .acquire_timeout(Duration::from_millis(timeout))
        .connect_with(opts)
        .await
        .map(Some)
        .map_err(sql_error)
}
fn table(g: &Value) -> String {
    format!("\"{}\".\"{}\"", text(&g["schema"]), text(&g["table"]))
}
fn schema(g: &Value) -> String {
    let all: Value =
        serde_json::from_str(include_str!("ingest_schemas.json")).unwrap_or(Value::Null);
    text(&all[&text(&g["id"])])
}
async fn probe(g: &Value) -> Value {
    let p = match pool(g, 4, 4000).await {
        Ok(Some(p)) => p,
        Ok(None) => return json!({"ok":false,"error":"not_configured"}),
        Err(e) => return json!({"ok":false,"error":e.code.unwrap_or_else(||"down".into())}),
    };
    if let Err(e) = sqlx::query("SELECT 1 AS ok").execute(&p).await {
        return json!({"ok":false,"error":sql_error(e).code.unwrap_or_else(||"down".into())});
    }
    let count = sqlx::query_scalar::<_, i64>(&format!(
        "SELECT count(*)::bigint AS n\n         FROM {}",
        table(g)
    ))
    .fetch_one(&p)
    .await
    .ok();
    p.close().await;
    json!({"ok":true,"ping":true,"blueprints":count,"schema":count.is_some()})
}
#[derive(Clone, Debug)]
pub struct Options {
    pub apply: bool,
    pub discover: bool,
    pub stream_all: bool,
    pub expansions: Vec<i64>,
    pub limit: Option<usize>,
    pub batch: usize,
    pub concurrency: usize,
    pub refresh: bool,
}
pub fn options(b: &Value) -> Options {
    let v = b
        .get("expansionIds")
        .or_else(|| b.get("expansion_ids"))
        .unwrap_or(&Value::Null);
    let expansions = if let Some(a) = v.as_array() {
        a.iter().filter_map(id).collect::<Vec<_>>()
    } else {
        id(v).into_iter().collect()
    };
    let apply = b["apply"] == true;
    let discover = b["discoverOnly"] == true
        || b["discover_only"] == true
        || (!apply && expansions.is_empty() && b["streamAll"] != true);
    let limit = match b.get("limit") {
        Some(v) if ["all", "none"].contains(&text(v).as_str()) => None,
        Some(v) if num(v).is_finite() => Some(num(v).max(0.0) as usize),
        _ => {
            if discover {
                None
            } else {
                Some(500)
            }
        }
    };
    let positive = |keys: &[&str], default| {
        keys.iter()
            .filter_map(|k| b.get(*k))
            .map(num)
            .find(|n| n.is_finite() && *n != 0.0)
            .map(|n| n.max(1.0) as usize)
            .unwrap_or(default)
    };
    Options {
        apply,
        discover,
        stream_all: b["streamAll"] == true || b["stream_all"] == true,
        expansions,
        limit,
        batch: positive(&["batchSize", "batch_size"], 500),
        concurrency: positive(&["concurrency"], 4),
        refresh: b["refresh"] == true,
    }
}
pub fn bounded_apply(o: &Options, b: &Value) -> ApiResult<()> {
    if !o.apply {
        return Ok(());
    }
    if o.stream_all && text(&b["confirm"]) != "stream-all" {
        return Err(coded(400,"Refusing unbounded --stream-all. Pass confirm=\"stream-all\" or bound expansionIds / limit.","INGEST_STREAM_ALL_CONFIRM"));
    }
    if !o.stream_all && o.expansions.is_empty() {
        return Err(coded(
            400,
            "Apply requires expansionIds or streamAll with confirm=\"stream-all\".",
            "INGEST_APPLY_BOUNDED",
        ));
    }
    Ok(())
}
async fn get(
    h: &reqwest::Client,
    path: &str,
    params: &[(&str, String)],
    token: &str,
) -> ApiResult<Vec<Value>> {
    if token.is_empty() {
        return Err(ApiError::new(
            500,
            "CARDTRADER_AUTH_TOKEN is required for CardTrader API discovery/import.",
        ));
    }
    let r = h
        .get(format!("https://api.cardtrader.com/api/v2{path}"))
        .query(params)
        .bearer_auth(token)
        .header("Accept", "application/json")
        .header("User-Agent", "pokoin-cardtrader-multigame-import/1.0")
        .timeout(Duration::from_secs(60))
        .send()
        .await?;
    if !r.status().is_success() {
        let status = r.status().as_u16();
        let body = r.text().await.unwrap_or_default();
        return Err(ApiError::new(
            500,
            format!("CardTrader {path} failed: HTTP {status}: {body}"),
        ));
    }
    let p: Value = r.json().await?;
    p.as_array()
        .or_else(|| p["array"].as_array())
        .cloned()
        .ok_or_else(|| ApiError::new(500, "Unexpected CardTrader response shape: object"))
}
fn normalized(v: &str) -> String {
    v.to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}
pub fn row(b: &Value, e: &Value) -> Value {
    let image = text(&b["image_url"]).trim().to_string();
    let tcg = if b["tcg_player_ids"].is_array() {
        b["tcg_player_ids"].clone()
    } else if b["tcg_player_id"].is_null() || b["tcg_player_id"] == "" {
        Value::Null
    } else {
        json!([b["tcg_player_id"]])
    };
    json!({"id":b["id"],"name":b["name"].as_str().unwrap_or(""),"version":b["version"],"game_id":b["game_id"],"category_id":b["category_id"],"expansion_id":b.get("expansion_id").filter(|v|!v.is_null()).unwrap_or(&e["id"]),"image_url":if image.is_empty()||image.contains("/fallbacks/card_uploader/"){Value::Null}else{json!(image)},"card_market_ids":b["card_market_ids"],"tcg_player_ids":tcg,"editable_properties":b.get("editable_properties").unwrap_or(&json!([])),"blueprint":b,"expansion":e})
}
const COLS: [&str; 12] = [
    "id",
    "name",
    "version",
    "game_id",
    "category_id",
    "expansion_id",
    "image_url",
    "card_market_ids",
    "tcg_player_ids",
    "editable_properties",
    "blueprint",
    "expansion",
];
fn sample(rows: &[Value]) -> Vec<Value> {
    rows.iter().take(25).map(|r|json!({"id":r["id"],"name":r["name"],"version":r["version"],"game_id":r["game_id"],"category_id":r["category_id"],"expansion_id":r["expansion_id"],"expansion_name":r["expansion"]["name"].as_str().unwrap_or(""),"image":!text(&r["blueprint"]["image"]["url"]).is_empty()||!text(&r["blueprint"]["image_url"]).is_empty()||!text(&r["image_url"]).is_empty()})).collect()
}
async fn process(
    p: &PgPool,
    h: &reqwest::Client,
    token: &str,
    g: &Value,
    o: &Options,
    e: &Value,
    remaining: Option<usize>,
) -> ApiResult<(Vec<Value>, usize, Vec<Value>, usize)> {
    let mut blue = get(
        h,
        "/blueprints/export",
        &[("expansion_id", text(&e["id"]))],
        token,
    )
    .await?;
    if let Some(n) = remaining {
        blue.truncate(n);
    }
    let mut seen = HashSet::new();
    let rows = blue
        .iter()
        .map(|b| row(b, e))
        .filter(|r| id(&r["id"]).is_some() && seen.insert(text(&r["id"])))
        .collect::<Vec<_>>();
    let ids = rows.iter().filter_map(|r| id(&r["id"])).collect::<Vec<_>>();
    let exists = if ids.is_empty() {
        HashSet::new()
    } else {
        sqlx::query_scalar::<_, String>(&format!(
            "select id::text as id from {} where id = any($1::bigint[])",
            table(g)
        ))
        .bind(ids)
        .fetch_all(p)
        .await
        .map_err(sql_error)?
        .into_iter()
        .collect::<HashSet<_>>()
    };
    let missing = rows
        .iter()
        .filter(|r| !exists.contains(&text(&r["id"])))
        .cloned()
        .collect::<Vec<_>>();
    let mut inserted = 0;
    if o.apply {
        for batch in missing.chunks(o.batch) {
            let mut placeholders = Vec::new();
            let mut params = Vec::new();
            let mut at = 1;
            for r in batch {
                let mut cols = Vec::new();
                for name in COLS {
                    let cast = if [
                        "card_market_ids",
                        "tcg_player_ids",
                        "editable_properties",
                        "blueprint",
                        "expansion",
                    ]
                    .contains(&name)
                    {
                        "::jsonb"
                    } else {
                        ""
                    };
                    cols.push(format!("${at}{cast}"));
                    at += 1;
                    params.push(r[name].clone());
                }
                placeholders.push(format!("({})", cols.join(", ")));
            }
            let sql=format!("\n    insert into {} ({})\n    values {}\n    on conflict (id) do nothing\n    returning id\n  ",table(g),COLS.iter().map(|c|format!("\"{c}\"")).collect::<Vec<_>>().join(", "),placeholders.join(", "));
            let mut q = sqlx::query(&sql);
            for (i, v) in params.iter().enumerate() {
                q = match COLS[i % COLS.len()] {
                    "id" => q.bind(id(v)),
                    "game_id" | "category_id" | "expansion_id" => q.bind(id(v).map(|n| n as i32)),
                    "name" | "version" | "image_url" => {
                        q.bind(if v.is_null() { None } else { Some(text(v)) })
                    }
                    _ => q.bind(v.clone()),
                };
            }
            inserted += q.fetch_all(p).await.map_err(sql_error)?.len();
        }
    }
    Ok((rows, exists.len(), missing, inserted))
}
pub async fn import(_state: &DomainState, g: &Value, o: &Options) -> ApiResult<Value> {
    let token = env("CARDTRADER_AUTH_TOKEN");
    let h = reqwest::Client::new();
    let all_games = get(&h, "/games", &[], &token).await?;
    let game = all_games
        .iter()
        .find(|v| {
            id(&v["id"]) == id(&g["cardtraderGameId"]) && id(&g["cardtraderGameId"]).is_some()
        })
        .or_else(|| {
            all_games.iter().find(|v| {
                let name = normalized(&format!(
                    "{} {}",
                    text(&v["name"]),
                    text(&v["display_name"])
                ));
                let needle = normalized(&text(&g["id"]));
                name == needle || name.contains(&needle)
            })
        })
        .cloned()
        .ok_or_else(|| {
            ApiError::new(
                500,
                format!(
                    "Could not find CardTrader game for \"{}\". Use --cardtrader-game-id.",
                    text(&g["id"])
                ),
            )
        })?;
    let game_id = id(&game["id"]).unwrap_or(0);
    let category_params = [("game_id", game_id.to_string())];
    let (cats, exps) = tokio::join!(
        get(&h, "/categories", &category_params, &token),
        get(&h, "/expansions", &[], &token)
    );
    let cats = cats
        .unwrap_or_default()
        .into_iter()
        .filter(|v| id(&v["game_id"]) == Some(game_id))
        .collect::<Vec<_>>();
    let mut exps = exps?
        .into_iter()
        .filter(|v| id(&v["game_id"]) == Some(game_id))
        .collect::<Vec<_>>();
    exps.sort_by_key(|e| id(&e["id"]));
    let selected = exps
        .iter()
        .filter(|e| {
            o.discover || o.stream_all || id(&e["id"]).is_some_and(|n| o.expansions.contains(&n))
        })
        .cloned()
        .collect::<Vec<_>>();
    let target = json!({"game":g["id"],"displayName":g["id"],"schema":g["schema"],"table":g["table"],"databaseUrlEnv":g["databaseUrlEnv"],"cdnKeyPrefix":g["cdnKeyPrefix"]});
    let mut summary = json!({"mode":if o.apply{"apply"}else{"dry-run"},"target":target,"cardtrader":{"apiBase":"https://api.cardtrader.com/api/v2","game":game,"selectedCategory":Value::Null,"categoryCount":cats.len(),"expansionCount":exps.len(),"selectedExpansionCount":selected.len(),"selectedExpansionIds":selected.iter().take(100).map(|e|e["id"].clone()).collect::<Vec<_>>()},"counts":{"fetched":0,"existingRaw":0,"missingRaw":0,"inserted":0,"failedExpansions":0},"blockers":[],"missingSamples":[],"expansionProgress":[]});
    if o.discover {
        summary["discovery"] = json!({"gamesConfigPath":"/app/config/cardtrader-marketplaces.example.json","categories":cats.iter().map(|v|json!({"id":v["id"],"name":v.get("name").or_else(||v.get("display_name")).unwrap_or(&json!("")),"game_id":v["game_id"]})).collect::<Vec<_>>(),"expansionSamples":selected.iter().take(25).map(|v|json!({"id":v["id"],"name":v["name"],"game_id":v["game_id"]})).collect::<Vec<_>>()});
        return Ok(summary);
    }
    let Some(p) = pool(g, o.concurrency, 10000).await? else {
        summary["blockers"] = json!([format!(
            "{} is not configured; cannot compare or upsert target {}.{}.",
            text(&g["databaseUrlEnv"]),
            text(&g["schema"]),
            text(&g["table"])
        )]);
        summary["schemaPlan"] = json!(schema(g));
        summary["imageResult"] = json!({"skipped":"images flag not set"});
        summary["refreshResult"] = if o.refresh {
            json!({"blocked":"database target is not configured"})
        } else {
            json!({"skipped":"refresh flag not set"})
        };
        summary["syncSearchResult"] = json!({"skipped":"sync-search flag not set"});
        return Ok(summary);
    };
    // No DDL here (least privilege): the target table is migration 123, applied by pokoin_migrator.
    if !o.apply {
        summary["schemaPlan"] = json!(schema(g));
    } else {
        let ready: bool = sqlx::query_scalar("select to_regclass($1) is not null")
            .bind(table(g))
            .fetch_one(&p)
            .await
            .map_err(sql_error)?;
        if !ready {
            p.close().await;
            summary["blockers"]=json!([format!("{} does not exist in {}. The ingest runs no DDL: apply scripts/sql/123_satellite_ingest_schemas.sql there as pokoin_migrator.",table(g),text(&g["database"]))]);
            summary["schemaPlan"] = json!(schema(g));
            return Ok(summary);
        }
    }
    let mut processed = 0;
    let mut fetched = 0;
    for e in &selected {
        if o.limit.is_some_and(|n| fetched >= n) {
            break;
        }
        match process(
            &p,
            &h,
            &token,
            g,
            o,
            e,
            o.limit.map(|n| n.saturating_sub(fetched)),
        )
        .await
        {
            Ok((rows, exists, missing, inserted)) => {
                fetched += rows.len();
                processed += 1;
                for (key, n) in [
                    ("fetched", rows.len()),
                    ("existingRaw", exists),
                    ("missingRaw", missing.len()),
                    ("inserted", inserted),
                ] {
                    summary["counts"][key] =
                        json!(summary["counts"][key].as_u64().unwrap_or(0) + n as u64);
                }
                if let Some(out) = summary["missingSamples"].as_array_mut() {
                    for r in sample(&missing) {
                        if out.len() >= 25 {
                            break;
                        }
                        out.push(r);
                    }
                }
                if !missing.is_empty() || processed == selected.len() {
                    if let Some(out) = summary["expansionProgress"].as_array_mut() {
                        out.push(json!({"expansion_id":e["id"],"expansion_name":e["name"],"fetched":rows.len(),"existingRaw":exists,"missingRaw":missing.len(),"inserted":inserted}));
                    }
                }
            }
            Err(err) => {
                summary["counts"]["failedExpansions"] =
                    json!(summary["counts"]["failedExpansions"].as_u64().unwrap_or(0) + 1);
                if let Some(out) = summary["expansionProgress"].as_array_mut() {
                    out.push(json!({"expansion_id":e["id"],"expansion_name":e["name"],"error":err.message}));
                }
            }
        }
    }
    summary["imageResult"] = json!({"skipped":"images flag not set"});
    summary["refreshResult"] = if o.refresh {
        json!({"blocked":"target refreshSql is not configured for this game"})
    } else {
        json!({"skipped":"refresh flag not set"})
    };
    summary["syncSearchResult"] = json!({"skipped":"sync-search flag not set"});
    p.close().await;
    Ok(summary)
}
pub async fn handle(
    s: &DomainState,
    h: &HeaderMap,
    u: &Uri,
    m: &Method,
    b: &Value,
) -> ApiResult<(u16, Value, Option<&'static str>)> {
    service_guard()?;
    if m == Method::OPTIONS {
        return Ok((204, Value::Null, Some("GET, POST, OPTIONS")));
    }
    let path = u
        .path()
        .strip_prefix("/api/ingest/")
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let raw = path
        .or_else(|| query_first(u, "game"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| text(&b["game"]));
    let service = || {
        let n = env("POKOIN_API_SERVICE_NAME");
        if n.is_empty() {
            "cardtrader-game-ingest-api".to_string()
        } else {
            n
        }
    };
    if raw.is_empty() {
        if m != Method::GET {
            return Ok((405, json!({"error":"Method not allowed."}), Some("GET")));
        }
        // The game list names databases, env vars and ports: ingest operators only.
        authorize(h)?;
        pin("")?;
        let scope = scoped();
        let rows = games()
            .into_iter()
            .filter(|g| scope.as_ref().is_none_or(|s| g["id"] == s.as_str()))
            .map(|g| public_game(&g))
            .collect::<Vec<_>>();
        return Ok((
            200,
            json!({"ok":true,"service":service(),"writer":"nespc-15t","pokemon":"pi","count":rows.len(),"games":rows}),
            None,
        ));
    }
    if m != Method::GET && m != Method::POST {
        return Ok((
            405,
            json!({"error":"Method not allowed."}),
            Some("GET, POST, OPTIONS"),
        ));
    }
    if m == Method::GET && pokemon(&raw) {
        return Err(coded(404,"Pokemon ingest stays on the Pi public API (api.pokoin.com). This ingest API writes non-Pokemon catalogs to nespc 15T.","POKEMON_STAYS_ON_PI"));
    }
    authorize(h)?;
    if pokemon(&raw) {
        return Err(coded(404,"Pokemon ingest stays on the Pi public API (api.pokoin.com). This ingest API writes non-Pokemon catalogs to nespc 15T.","POKEMON_STAYS_ON_PI"));
    }
    let g = game(&raw).ok_or_else(|| {
        coded(
            404,
            format!("Unknown ingest game \"{raw}\"."),
            "UNKNOWN_INGEST_GAME",
        )
    })?;
    pin(&text(&g["id"]))?;
    if m == Method::GET {
        let postgres = probe(&g).await;
        return Ok((
            if postgres["ok"] == true { 200 } else { 503 },
            json!({"ok":postgres["ok"],"service":service(),"game":public_game(&g),"postgres":postgres,"cardtraderToken":!env("CARDTRADER_AUTH_TOKEN").is_empty()||!env("CARDTRADER_API_TOKEN").is_empty()}),
            None,
        ));
    }
    let o = options(b);
    bounded_apply(&o, b)?;
    if database_url(&g).is_empty() && (o.apply || !o.discover) {
        return Err(coded(
            503,
            format!("{} is not configured for 15T.", text(&g["databaseUrlEnv"])),
            "INGEST_DATABASE_URL_MISSING",
        ));
    }
    let summary = import(s, &g, &o).await?;
    Ok((
        200,
        json!({"ok":true,"game":public_game(&g),"apply":o.apply,"discoverOnly":o.discover,"images":false,"summary":summary}),
        None,
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn live_targets_and_aliases() {
        assert_eq!(games().len(), 24);
        assert_eq!(game("Yu-Gi-Oh!").unwrap()["id"], "yugioh");
        assert_eq!(
            game("op").unwrap()["databaseUrlEnv"],
            "ONE_PIECE_MARKETPLACE_DATABASE_URL"
        );
        assert!(pokemon("pokémon"));
        assert!(game("pokemon").is_none());
    }
    #[test]
    fn apply_is_bounded() {
        assert_eq!(
            bounded_apply(&options(&json!({"apply":true})), &json!({}))
                .unwrap_err()
                .code
                .as_deref(),
            Some("INGEST_APPLY_BOUNDED")
        );
        assert!(bounded_apply(
            &options(&json!({"apply":true,"streamAll":true})),
            &json!({"confirm":"stream-all"})
        )
        .is_ok());
        assert!(options(&json!({})).discover);
        assert_eq!(options(&json!({"expansionIds":[2]})).limit, Some(500));
    }
    #[tokio::test]
    async fn game_list_needs_the_ingest_secret() {
        // Only this test sets the ingest secret; the listing names databases and env vars.
        std::env::set_var("CARDTRADER_INGEST_SECRET", "ingest-test-secret");
        let s = DomainState::for_test();
        let u: Uri = "/api/cardtrader-game-ingest".parse().unwrap();
        let e = handle(&s, &HeaderMap::new(), &u, &Method::GET, &Value::Null)
            .await
            .unwrap_err();
        assert_eq!(e.status, 401);
        let mut h = HeaderMap::new();
        h.insert("authorization", "Bearer wrong".parse().unwrap());
        let e = handle(&s, &h, &u, &Method::GET, &Value::Null)
            .await
            .unwrap_err();
        assert_eq!(e.status, 401);
        h.insert(
            "authorization",
            "Bearer ingest-test-secret".parse().unwrap(),
        );
        let (status, body, _) = handle(&s, &h, &u, &Method::GET, &Value::Null)
            .await
            .unwrap();
        assert_eq!(status, 200);
        assert_eq!(body["count"], 24);
    }
    #[test]
    fn row_and_schema_preserve_source() {
        let r = row(
            &json!({"id":1,"name":"x","game_id":15,"tcg_player_id":9,"image_url":"https://a/fallbacks/card_uploader/b.jpg"}),
            &json!({"id":2,"name":"Set"}),
        );
        assert_eq!(r["expansion_id"], 2);
        assert_eq!(r["tcg_player_ids"], json!([9]));
        assert!(r["image_url"].is_null());
        assert!(schema(&game("op").unwrap())
            .contains("\"marketplace_one_piece\".\"cardtrader_blueprints\""));
        assert_eq!(sample(&[r])[0]["expansion_name"], "Set");
    }
    /// Migration 123 is generated from `ingest_schemas.json`; `POKOIN_BLESS=1 cargo test -p pokoin-external migration_123` rewrites it.
    #[test]
    fn migration_123_matches_ingest_schemas() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../scripts/sql/123_satellite_ingest_schemas.sql"
        );
        let want = migration_123();
        if std::env::var("POKOIN_BLESS").as_deref() == Ok("1") {
            std::fs::write(path, &want).unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(path).unwrap_or_default(),
            want,
            "run POKOIN_BLESS=1 cargo test -p pokoin-external migration_123"
        );
    }
    fn migration_123() -> String {
        let all: serde_json::Map<String, Value> =
            serde_json::from_str(include_str!("ingest_schemas.json")).unwrap();
        let mut out=String::from("-- Satellite catalog schemas of the admin game ingest (`pokoin-rust/crates/external/src/game_ingest.rs`),\n-- generated from `ingest_schemas.json` by the test `migration_123_matches_ingest_schemas`; do not edit.\n-- The ingest ran this DDL itself when asked (`ensureSchema`) until 2026-10-15; it runs no DDL now\n-- and reports a blocker when its target table is missing.\n--\n-- psql only (`\\gset`/`\\if`): apply to every pokoin_<game> database on the nezopt writer as\n-- pokoin_migrator; each database runs only its own block. Idempotent.\n");
        for (id, ddl) in &all {
            let database = game(id).map(|g| text(&g["database"])).unwrap_or_default();
            out.push_str(&format!("\nselect current_database() = '{database}' as is_{id} \\gset\n\\if :is_{id}\n{}\n\\endif\n",ddl.as_str().unwrap_or("").trim_end()));
        }
        out
    }
}
