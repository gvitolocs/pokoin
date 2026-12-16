use super::{clipped, now_ms, read_pool, redis_connection, text, Options};
use anyhow::{bail, Context, Result};
use serde_json::Value;
use sqlx::PgPool;
const PREFIX: &str = "pokoin:card:";
/// Every row passes `coalesce(projected_at, imported_at, now()) >= since`.
const FULL_SINCE: &str = "1970-01-01T00:00:00.000Z";
const BATCH: usize = 500;
// Verbatim FT.CREATE arguments from the retired Node redis-search-reindex.js.
const INDEX_SCHEMA: &[&str] = &[
    "ON", "HASH", "PREFIX", "1", PREFIX, "STOPWORDS", "0", "SCHEMA",
    "name", "TEXT", "WEIGHT", "5",
    "name_normalized", "TEXT", "WEIGHT", "4",
    "name_compact", "TEXT", "WEIGHT", "5", "NOSTEM",
    "nicknames", "TEXT", "WEIGHT", "3",
    "card_number", "TEXT", "WEIGHT", "2", "NOSTEM",
    "set_name", "TEXT", "WEIGHT", "0.4",
    "expansion_name", "TEXT", "WEIGHT", "0.4",
    "language", "TAG",
    "effective_print_bucket", "TAG",
    "nationality", "TAG",
    "search_weight", "NUMERIC", "SORTABLE",
    "card_id", "TAG",
    "rarity", "TEXT", "NOINDEX",
    "cdn_image_url", "TEXT", "NOINDEX",
];
// Verbatim SELECT from the retired Node redis-search-delta.js.
const DELTA_SQL: &str = r#"
    select
      c.card_id::text as card_id,
      c.name,
      public.marketplace_search_normalize(c.name) as name_normalized,
      public.marketplace_search_compact(c.name) as name_compact,
      coalesce(c.set_name, '') as set_name,
      coalesce(c.expansion_name, '') as expansion_name,
      coalesce(c.card_number, '') as card_number,
      coalesce(c.rarity, '') as rarity,
      coalesce(c.item_kind, 'single') as item_kind,
      coalesce(c.product_variant, '') as product_variant,
      coalesce(c.cdn_image_url, c.image_url, '') as cdn_image_url,
      coalesce(c.search_weight, 0) as search_weight,
      coalesce((
        select e.nationality
        from public.pokoin_pokemon_expansions e
        where e.name = c.set_name
        limit 1
      ), '') as nationality
    from public.marketplace_search_candidates c
    where coalesce(c.projected_at, c.imported_at, now()) >= $1::timestamptz
    order by c.card_id asc
"#;
fn since_iso(explicit: Option<&str>, env: Option<&str>, now: i64) -> Result<String> {
    let value = explicit.or(env).filter(|s| !s.is_empty());
    let ms = match value {
        Some(value) => pokoin_accounts::domain::portfolio_history::coerce_date_millis(Some(
            &Value::String(value.into()),
        ))
        .context("Invalid time value")?,
        None => now - 10 * 60 * 1000,
    };
    let mut iso = pokoin_external::time_util::iso_from_ms(ms);
    if !iso.contains('.') && iso.ends_with('Z') {
        iso = format!("{}.000Z", iso.trim_end_matches('Z'));
    }
    Ok(iso)
}
fn print_bucket(nationality: &str) -> &'static str {
    match nationality.trim().to_lowercase().as_str() {
        "japanese" | "ja" | "jp" => "japanese",
        "korean" | "ko" => "korean",
        "chinese" | "zh" | "cn" | "zht" => "chinese",
        "indonesian" | "id" => "indonesian",
        "thai" | "th" => "thai",
        "western" | "european" | "eu" | "american" | "us" | "french" | "fr" | "german" | "de" => {
            "western"
        }
        _ => "unknown",
    }
}

fn is_overnumbered_number(card_number: &str) -> bool {
    let bytes = card_number.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b'/' {
                let left = &card_number[start..i];
                let denom_start = i + 1;
                let mut j = denom_start;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if j > denom_start {
                    let right = &card_number[denom_start..j];
                    if let (Ok(num), Ok(den)) = (left.parse::<u64>(), right.parse::<u64>()) {
                        if den > 0 && num > den {
                            return true;
                        }
                    }
                    i = j;
                    continue;
                }
            }
        } else {
            i += 1;
        }
    }
    false
}

fn contains_word(haystack: &str, word: &str) -> bool {
    haystack
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| part.eq_ignore_ascii_case(word))
}

fn search_nicknames(row: &Value) -> String {
    let item_kind = text(row.get("item_kind"));
    if !item_kind.is_empty() && !item_kind.eq_ignore_ascii_case("single") {
        return String::new();
    }
    let rarity = text(row.get("rarity"));
    let card_number = text(row.get("card_number"));
    let product_variant = text(row.get("product_variant"));
    if contains_word(&rarity, "showcase") || contains_word(&product_variant, "showcase") {
        return "overnumbered|showcase|secret".into();
    }
    if is_overnumbered_number(&card_number)
        || contains_word(&rarity, "secret")
        || contains_word(&card_number, "secret")
    {
        return "overnumbered|secret".into();
    }
    String::new()
}

fn hash_fields(row: &Value) -> Option<(String, Vec<(String, String)>)> {
    let id = text(row.get("card_id")).trim().to_string();
    if id.is_empty() {
        return None;
    }
    let name = text(row.get("name"));
    let nationality = text(row.get("nationality"));
    let weight = row
        .get("search_weight")
        .and_then(|v| {
            v.as_f64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        })
        .unwrap_or(0.0);
    let mut fields = vec![
        ("card_id".into(), id.clone()),
        ("name".into(), name.clone()),
        ("name_group".into(), name),
    ];
    for field in [
        "name_normalized",
        "name_compact",
        "nicknames",
        "card_number",
        "set_name",
        "expansion_name",
        "rarity",
        "cdn_image_url",
    ] {
        fields.push((
            field.into(),
            if field == "nicknames" {
                search_nicknames(row)
            } else {
                text(row.get(field))
            },
        ));
    }
    fields.extend([
        ("language".into(), "en".into()),
        ("nationality".into(), nationality.to_lowercase()),
        (
            "effective_print_bucket".into(),
            print_bucket(&nationality).into(),
        ),
        (
            "search_weight".into(),
            if weight == 0.0 {
                "0".into()
            } else {
                weight.to_string()
            },
        ),
    ]);
    Some((format!("{PREFIX}{id}"), fields))
}
trait Backend {
    async fn ping(&mut self) -> Result<String>;
    async fn index_exists(&mut self, index: &str) -> bool;
    async fn rows(&mut self, since: &str) -> Result<Vec<Value>>;
    async fn write(&mut self, key: &str, fields: &[(String, String)]) -> Result<()>;
    /// FT.DROPINDEX (keeping the hashes) then FT.CREATE with `INDEX_SCHEMA`.
    async fn recreate_index(&mut self, index: &str) -> Result<()>;
    async fn write_batch(&mut self, docs: &[(String, Vec<(String, String)>)]) -> Result<()> {
        for (key, fields) in docs {
            self.write(key, fields).await?;
        }
        Ok(())
    }
}
async fn ping(backend: &mut impl Backend) -> Result<()> {
    let ping = backend.ping().await?;
    if ping != "PONG" {
        bail!("redis ping {}", clipped(&ping, 100));
    }
    Ok(())
}
/// HSET every row from `since` in pipelined batches; returns the document count.
async fn load(backend: &mut impl Backend, since: &str, dry_run: bool) -> Result<usize> {
    let mut written = 0;
    let mut batch = Vec::with_capacity(BATCH);
    for row in backend.rows(since).await? {
        let Some(doc) = hash_fields(&row) else {
            continue;
        };
        written += 1;
        if dry_run {
            continue;
        }
        batch.push(doc);
        if batch.len() >= BATCH {
            backend.write_batch(&batch).await?;
            batch.clear();
        }
    }
    if !batch.is_empty() {
        backend.write_batch(&batch).await?;
    }
    Ok(written)
}
/// Redis is disposable: a missing index (Redis restarted) is rebuilt in full
/// instead of failing, which the overflow CronJob used to do with `|| reindex`.
async fn delta(
    backend: &mut impl Backend,
    index: &str,
    since: &str,
    dry_run: bool,
) -> Result<usize> {
    ping(backend).await?;
    if !backend.index_exists(index).await {
        tracing::warn!(%index, "redis index missing; rebuilding it in full");
        return reindex(backend, index, dry_run).await;
    }
    load(backend, since, dry_run).await
}
/// Port of the retired Node `redis-search-reindex.js`: recreate the index and load every candidate.
async fn reindex(backend: &mut impl Backend, index: &str, dry_run: bool) -> Result<usize> {
    ping(backend).await?;
    if !dry_run {
        backend.recreate_index(index).await?;
    }
    load(backend, FULL_SINCE, dry_run).await
}
struct Native {
    pool: PgPool,
    redis: redis::aio::ConnectionManager,
}
impl Backend for Native {
    async fn ping(&mut self) -> Result<String> {
        Ok(redis::cmd("PING").query_async(&mut self.redis).await?)
    }
    async fn index_exists(&mut self, index: &str) -> bool {
        redis::cmd("FT.INFO")
            .arg(index)
            .query_async::<redis::Value>(&mut self.redis)
            .await
            .is_ok()
    }
    async fn rows(&mut self, since: &str) -> Result<Vec<Value>> {
        let mut connection = self.pool.acquire().await?;
        sqlx::query("set statement_timeout = 0")
            .execute(&mut *connection)
            .await?;
        let sql = format!("select row_to_json(delta) from ({DELTA_SQL}) delta");
        Ok(sqlx::query_scalar::<_, Value>(&sql)
            .bind(since)
            .fetch_all(&mut *connection)
            .await?)
    }
    async fn write(&mut self, key: &str, fields: &[(String, String)]) -> Result<()> {
        let mut command = redis::cmd("HSET");
        command.arg(key);
        for (name, value) in fields {
            command.arg(name).arg(value);
        }
        command.query_async::<i64>(&mut self.redis).await?;
        Ok(())
    }
    async fn recreate_index(&mut self, index: &str) -> Result<()> {
        // Unknown index is fine: this is the first build or Redis restarted.
        let _ = redis::cmd("FT.DROPINDEX")
            .arg(index)
            .query_async::<redis::Value>(&mut self.redis)
            .await;
        let mut create = redis::cmd("FT.CREATE");
        create.arg(index);
        for part in INDEX_SCHEMA {
            create.arg(*part);
        }
        create
            .query_async::<redis::Value>(&mut self.redis)
            .await
            .context("FT.CREATE failed")?;
        Ok(())
    }
    async fn write_batch(&mut self, docs: &[(String, Vec<(String, String)>)]) -> Result<()> {
        let mut pipe = redis::pipe();
        for (key, fields) in docs {
            pipe.cmd("HSET").arg(key);
            for (name, value) in fields {
                pipe.arg(name).arg(value);
            }
            pipe.ignore();
        }
        pipe.query_async::<()>(&mut self.redis).await?;
        Ok(())
    }
}
fn index_name() -> String {
    std::env::var("POKOIN_REDIS_INDEX").unwrap_or_else(|_| "pokoin:cards".into())
}
pub(super) async fn run_reindex(options: &Options) -> Result<()> {
    let index = index_name();
    let mut backend = Native {
        pool: read_pool().await?,
        redis: redis_connection().await?,
    };
    let started = std::time::Instant::now();
    let indexed = reindex(&mut backend, &index, options.dry_run).await?;
    println!(
        "{}",
        serde_json::json!({"indexed": indexed, "ms": started.elapsed().as_millis() as u64, "index": index, "dryRun": options.dry_run})
    );
    Ok(())
}
pub(super) async fn run(options: &Options) -> Result<()> {
    let since = since_iso(
        options.since.as_deref(),
        std::env::var("REDIS_DELTA_SINCE").ok().as_deref(),
        now_ms(),
    )?;
    let index = index_name();
    let mut backend = Native {
        pool: read_pool().await?,
        redis: redis_connection().await?,
    };
    let written = delta(&mut backend, &index, &since, options.dry_run).await?;
    println!(
        "redis delta since {since}: {written} documents index={index}{}",
        if options.dry_run { " (dry run)" } else { "" }
    );
    Ok(())
}

#[cfg(test)]
mod overnumbered_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn assigns_overnumbered_secret_nicknames_for_overnumbered_pokemon_singles() {
        let ir = json!({
            "card_id": "522668",
            "name": "Caterpie",
            "card_number": "Illustration Rare | 172/165",
            "rarity": "Card",
            "item_kind": "single"
        });
        assert_eq!(search_nicknames(&ir), "overnumbered|secret");

        let secret = json!({
            "card_id": "171622",
            "name": "Mew",
            "card_number": "025/025",
            "rarity": "Secret Rare",
            "item_kind": "single"
        });
        assert_eq!(search_nicknames(&secret), "overnumbered|secret");

        let base = json!({
            "card_id": "522000",
            "name": "Pikachu",
            "card_number": "025/165",
            "rarity": "Common",
            "item_kind": "single"
        });
        assert_eq!(search_nicknames(&base), "");

        let sealed = json!({
            "card_id": "999999",
            "name": "Booster Box",
            "card_number": "201/165",
            "rarity": "Secret Rare",
            "item_kind": "product"
        });
        assert_eq!(search_nicknames(&sealed), "");
    }
}
