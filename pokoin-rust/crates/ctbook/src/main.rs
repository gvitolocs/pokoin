//! `ctbook stats [--quality Q] <book.json[.gz]>...` — sizes, timings and a round-trip check per book
//!   (books share one in-memory seller dictionary, as in a nightly folder).
//! `ctbook encode [--quality Q] <in.json[.gz]> <out.ctb>` — self-contained `CTB1`.
//! `ctbook decode <in.ctb>` — compact JSON to stdout (`CTB2` reads `sellers.jsonl` next to it).
//! `ctbook convert [--quality Q] [--jobs N] [--delete] <book.json.gz>...` — write `<book>.ctb` next to
//!   each book with the folder's `sellers.jsonl`, read it back from disk and compare it byte for byte
//!   with the original; with `--delete` the `.json.gz` is removed only after that check passed.
//! `ctbook index <listing-books-dir> [--jobs N] [--quality Q] [--out PATH]` — build the compact
//!   `CTIX` seller-inverted index (`seller-index.ctix`) across all `.ctb` books in one parallel pass.
//! `ctbook seller <listing-books-dir> <username-or-id> [--items] [--top N] [--game ID] [--jobs N] [--json]`
//!   — millisecond seller stock valuation from `seller-index.ctix`, or sub-second full line-item
//!   breakdown (`--items`) by scanning only the `.ctb` books in the seller's inverted posting list.
//! `ctbook sellers <listing-books-dir> [--top N] [--country CC] [--game ID] [--sort asking|floor|qty|listings] [--search SUBSTR] [--json]`
//!   — instant multi-game seller leaderboard / search from `seller-index.ctix`.
//! `ctbook blueprint <listing-books-dir> <blueprint_id> [--game ID] [--jobs N] [--json]`
//!   — full active orderbook for one blueprint across `.ctb` books.
//! `ctbook pg-copy <listing-books-dir> --date YYYY-MM-DD`
//!   — stream PostgreSQL `COPY ... FROM STDIN` TSV rows from `seller-index.ctix`.

use std::collections::BTreeMap;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};
use std::time::Instant;

use ctbook::seller_index::{
    self, SellerIndexFile, SELLER_INDEX_FILE,
};
use ctbook::{Sellers, SELLERS_FILE};

fn take_option(args: &mut Vec<String>, name: &str) -> Option<String> {
    let at = args.iter().position(|arg| arg == name)?;
    let value = args.get(at + 1).cloned();
    args.drain(at..(at + 2).min(args.len()));
    value
}

fn take_flag(args: &mut Vec<String>, name: &str) -> bool {
    match args.iter().position(|arg| arg == name) {
        Some(at) => {
            args.remove(at);
            true
        }
        None => false,
    }
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let quality = take_option(&mut args, "--quality")
        .and_then(|q| q.parse().ok())
        .unwrap_or(9u32);
    let jobs = take_option(&mut args, "--jobs")
        .and_then(|n| n.parse().ok())
        .unwrap_or(4usize)
        .max(1);
    let delete = take_flag(&mut args, "--delete");
    let json_out = take_flag(&mut args, "--json");
    let items_flag = take_flag(&mut args, "--items");
    let game_filter = take_option(&mut args, "--game").and_then(|g| g.parse::<u16>().ok());
    let top_n = take_option(&mut args, "--top")
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(20);
    let country = take_option(&mut args, "--country");
    let sort_by = take_option(&mut args, "--sort").unwrap_or_else(|| "asking".to_string());
    let search = take_option(&mut args, "--search");
    let out_path = take_option(&mut args, "--out");
    let date_arg = take_option(&mut args, "--date");

    let result = match args.first().map(String::as_str) {
        Some("stats") if args.len() > 1 => stats(&args[1..], quality),
        Some("encode") if args.len() == 3 => encode(&args[1], &args[2], quality),
        Some("decode") if args.len() == 2 => decode(&args[1]),
        Some("convert") if args.len() > 1 => convert(&args[1..], quality, jobs, delete),
        Some("index") if args.len() == 2 => {
            // Default index compression quality to 6 (fast ~150ms encode, ~15ms decode) unless overridden.
            let ix_q = if quality == 9 { 6 } else { quality };
            cmd_index(Path::new(&args[1]), jobs, ix_q, out_path.as_deref())
        }
        Some("seller") if args.len() == 3 => cmd_seller(
            Path::new(&args[1]),
            &args[2],
            items_flag,
            game_filter,
            top_n,
            jobs,
            json_out,
        ),
        Some("sellers") if args.len() == 2 => cmd_sellers(
            Path::new(&args[1]),
            top_n,
            country.as_deref(),
            game_filter,
            &sort_by,
            search.as_deref(),
            json_out,
        ),
        Some("blueprint") if args.len() == 3 => {
            match args[2].trim().parse::<u64>() {
                Ok(bp_id) => cmd_blueprint(Path::new(&args[1]), bp_id, game_filter, jobs, json_out),
                Err(_) => Err(format!("invalid blueprint id: {}", args[2])),
            }
        }
        Some("pg-copy") if args.len() == 2 => match date_arg {
            Some(date) => cmd_pg_copy(Path::new(&args[1]), &date),
            None => Err("pg-copy requires --date YYYY-MM-DD".to_string()),
        },
        _ => Err(
            "usage: ctbook stats|encode|decode|convert|index|seller|sellers|blueprint|pg-copy [options] ..."
                .to_string(),
        ),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ctbook: {error}");
            ExitCode::FAILURE
        }
    }
}

fn fmt_eur(cents: i64) -> String {
    let neg = cents < 0;
    let abs = cents.unsigned_abs();
    let euros = abs / 100;
    let rem = abs % 100;
    if neg {
        format!("-€{euros}.{rem:02}")
    } else {
        format!("€{euros}.{rem:02}")
    }
}

fn game_label(id: u16) -> &'static str {
    match id {
        1 => "Magic",
        4 => "Yu-Gi-Oh!",
        5 => "Pokémon",
        6 => "Flesh and Blood",
        8 => "Digimon",
        9 => "Dragon Ball Super",
        10 => "Vanguard",
        15 => "One Piece",
        18 => "Lorcana",
        20 => "Star Wars Unlimited",
        21 => "Union Arena",
        22 => "Riftbound",
        23 => "Gundam",
        24 => "Sorcery",
        26 => "Palworld",
        27 => "Cyberpunk",
        _ => "Other",
    }
}

fn cmd_index(dir: &Path, jobs: usize, quality: u32, out: Option<&str>) -> Result<(), String> {
    let started = Instant::now();
    let index = seller_index::build_index(dir, jobs).map_err(|e| e.to_string())?;
    let target = out
        .map(PathBuf::from)
        .unwrap_or_else(|| dir.join(SELLER_INDEX_FILE));
    let bytes = seller_index::write_index_file(&target, &index, quality).map_err(|e| e.to_string())?;
    let total_listings: u64 = index.books.iter().map(|b| b.listings).sum();
    println!(
        "{}\tbooks {}\tlistings {}\tsellers {}\tindex {} B\t{:.2} s",
        target.display(),
        index.books.len(),
        total_listings,
        index.sellers.len(),
        bytes,
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

fn load_optional_index(dir: &Path) -> Result<Option<SellerIndexFile>, String> {
    let path = dir.join(SELLER_INDEX_FILE);
    if !path.exists() {
        return Ok(None);
    }
    seller_index::load_index_file(&path)
        .map(Some)
        .map_err(|e| e.to_string())
}

fn cmd_seller(
    dir: &Path,
    query: &str,
    items: bool,
    game_filter: Option<u16>,
    top_n: usize,
    jobs: usize,
    json_out: bool,
) -> Result<(), String> {
    let started = Instant::now();
    let index = load_optional_index(dir)?;

    if !items {
        if let Some(ref idx) = index {
            let rec = seller_index::find_seller(idx, query)
                .ok_or_else(|| format!("seller '{query}' not found in {}", SELLER_INDEX_FILE))?;
            if json_out {
                let mut out = std::io::stdout().lock();
                serde_json::to_writer_pretty(&mut out, rec).map_err(|e| e.to_string())?;
                out.write_all(b"\n").map_err(|e| e.to_string())?;
                return Ok(());
            }
            let ask = rec.total_asking_cents(game_filter);
            let floor = rec.total_floor_cents(game_filter);
            let qty = rec.total_qty(game_filter);
            let listings = rec.total_listings(game_filter);
            let sole_listings: u32 = rec
                .games
                .iter()
                .filter(|g| game_filter.is_none_or(|id| g.game_id == id))
                .map(|g| g.sole_seller_listings)
                .sum();
            let sole_ask: i64 = rec
                .games
                .iter()
                .filter(|g| game_filter.is_none_or(|id| g.game_id == id))
                .map(|g| g.sole_seller_asking_cents)
                .sum();
            let unique_bps: u32 = rec
                .games
                .iter()
                .filter(|g| game_filter.is_none_or(|id| g.game_id == id))
                .map(|g| g.unique_blueprints)
                .sum();

            println!(
                "Seller: {} (id={}, country={}, type={}, hub={}, zero_sealed={})",
                rec.username,
                rec.seller_id,
                rec.country_code,
                rec.user_type,
                rec.can_sell_via_hub,
                rec.can_sell_sealed_with_ct_zero
            );
            println!(
                "Totals: {} listings | {} qty | {} unique blueprints | Asking {} | Exact-Facet Floor {} | Sole-Seller {} ({}) | {:.1} ms (from CTIX)",
                listings,
                qty,
                unique_bps,
                fmt_eur(ask),
                fmt_eur(floor),
                sole_listings,
                fmt_eur(sole_ask),
                started.elapsed().as_secs_f64() * 1000.0
            );
            println!("\nBy game:");
            for g in &rec.games {
                if game_filter.is_some_and(|id| g.game_id != id) {
                    continue;
                }
                println!(
                    "  [{:>2}] {:<20} {:>6} listings | {:>7} qty | ask {:>12} | floor {:>12} | sole {}",
                    g.game_id,
                    game_label(g.game_id),
                    g.listing_count,
                    g.total_qty,
                    fmt_eur(g.asking_cents),
                    fmt_eur(g.market_floor_cents),
                    g.sole_seller_listings
                );
            }
            let mut top_all: Vec<_> = rec
                .games
                .iter()
                .filter(|g| game_filter.is_none_or(|id| g.game_id == id))
                .flat_map(|g| g.top_items.iter())
                .collect();
            top_all.sort_by(|a, b| b.line_cents.cmp(&a.line_cents));
            println!("\nTop {} items:", top_n.min(top_all.len()));
            for it in top_all.into_iter().take(top_n) {
                println!(
                    "  bp={:<7} {:>2}x {:>10} (floor {:>10}) [{} / {}] {} — {}",
                    it.blueprint_id,
                    it.quantity,
                    fmt_eur(it.unit_cents),
                    fmt_eur(it.floor_unit_cents),
                    it.condition,
                    it.language,
                    it.name,
                    it.expansion
                );
            }
            return Ok(());
        }
    }

    let report = seller_index::query_seller_items(dir, index.as_ref(), query, game_filter, jobs)
        .map_err(|e| e.to_string())?;
    if json_out {
        let mut out = std::io::stdout().lock();
        serde_json::to_writer_pretty(&mut out, &report).map_err(|e| e.to_string())?;
        out.write_all(b"\n").map_err(|e| e.to_string())?;
        return Ok(());
    }
    println!(
        "Seller: {} (id={}, country={}, type={}, hub={}, zero_sealed={})",
        report.username,
        report.seller_id,
        report.country_code,
        report.user_type,
        report.can_sell_via_hub,
        report.can_sell_sealed_with_ct_zero
    );
    println!(
        "Totals: {} listings | {} qty | {} unique blueprints | Asking {} | Exact-Facet Floor {} | Market-Capped {} | Sole-Seller {} ({})",
        report.listing_count,
        report.total_qty,
        report.unique_blueprints,
        fmt_eur(report.asking_cents),
        fmt_eur(report.market_floor_cents),
        fmt_eur(report.market_capped_cents),
        report.sole_seller_listings,
        fmt_eur(report.sole_seller_asking_cents)
    );
    println!(
        "Scan: {}/{} books decoded in {:.1} ms",
        report.books_scanned,
        report.total_books_in_archive,
        started.elapsed().as_secs_f64() * 1000.0
    );
    println!("\nBy game:");
    for b in &report.by_game {
        println!(
            "  {:<12} {:>6} listings | {:>7} qty | ask {:>12} | floor {:>12}",
            b.key,
            b.listings,
            b.total_qty,
            fmt_eur(b.asking_cents),
            fmt_eur(b.market_floor_cents)
        );
    }
    println!("\nBy condition:");
    for b in &report.by_condition {
        println!(
            "  {:<18} {:>6} listings | {:>7} qty | ask {:>12} | floor {:>12}",
            b.key,
            b.listings,
            b.total_qty,
            fmt_eur(b.asking_cents),
            fmt_eur(b.market_floor_cents)
        );
    }
    println!("\nBy language:");
    for b in &report.by_language {
        println!(
            "  {:<10} {:>6} listings | {:>7} qty | ask {:>12} | floor {:>12}",
            b.key,
            b.listings,
            b.total_qty,
            fmt_eur(b.asking_cents),
            fmt_eur(b.market_floor_cents)
        );
    }
    println!("\nBy price tier:");
    for b in &report.by_tier {
        println!(
            "  {:<10} {:>6} listings | {:>7} qty | ask {:>12} | floor {:>12}",
            b.key,
            b.listings,
            b.total_qty,
            fmt_eur(b.asking_cents),
            fmt_eur(b.market_floor_cents)
        );
    }
    println!("\nTop {} items:", top_n.min(report.items.len()));
    for it in report.items.iter().take(top_n) {
        println!(
            "  [g{}] bp={:<7} {:>2}x {:>10} (floor {:>10}{}) [{} / {}] {} — {}",
            it.game_id,
            it.blueprint_id,
            it.quantity,
            fmt_eur(it.unit_cents),
            fmt_eur(it.floor_unit_cents),
            if it.sole_seller { " SOLE" } else { "" },
            it.condition,
            it.language,
            it.name,
            it.expansion
        );
    }
    Ok(())
}

fn cmd_sellers(
    dir: &Path,
    top_n: usize,
    country: Option<&str>,
    game_filter: Option<u16>,
    sort_by: &str,
    search: Option<&str>,
    json_out: bool,
) -> Result<(), String> {
    let started = Instant::now();
    let idx = seller_index::load_index_file(&dir.join(SELLER_INDEX_FILE))
        .map_err(|e| format!("{e} (run `ctbook index {}` first)", dir.display()))?;
    let search_lc = search.map(|s| s.to_ascii_lowercase());
    let mut matched: Vec<_> = idx
        .sellers
        .iter()
        .filter(|s| country.is_none_or(|c| s.country_code.eq_ignore_ascii_case(c)))
        .filter(|s| game_filter.is_none_or(|gid| s.games.iter().any(|g| g.game_id == gid)))
        .filter(|s| {
            search_lc
                .as_deref()
                .is_none_or(|needle| s.username.to_ascii_lowercase().contains(needle))
        })
        .collect();

    match sort_by {
        "floor" => matched.sort_by(|a, b| {
            b.total_floor_cents(game_filter)
                .cmp(&a.total_floor_cents(game_filter))
        }),
        "qty" => matched.sort_by(|a, b| {
            b.total_qty(game_filter)
                .cmp(&a.total_qty(game_filter))
        }),
        "listings" => matched.sort_by(|a, b| {
            b.total_listings(game_filter)
                .cmp(&a.total_listings(game_filter))
        }),
        _ => matched.sort_by(|a, b| {
            b.total_asking_cents(game_filter)
                .cmp(&a.total_asking_cents(game_filter))
        }),
    }

    let shown: Vec<_> = matched.into_iter().take(top_n).collect();
    if json_out {
        let mut out = std::io::stdout().lock();
        serde_json::to_writer_pretty(&mut out, &shown).map_err(|e| e.to_string())?;
        out.write_all(b"\n").map_err(|e| e.to_string())?;
        return Ok(());
    }
    println!(
        "rank\tseller_id\tusername\tcountry\tlistings\tqty\tasking_eur\tfloor_eur\tbooks\t({:.1} ms)",
        started.elapsed().as_secs_f64() * 1000.0
    );
    for (i, s) in shown.iter().enumerate() {
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            i + 1,
            s.seller_id,
            s.username,
            s.country_code,
            s.total_listings(game_filter),
            s.total_qty(game_filter),
            fmt_eur(s.total_asking_cents(game_filter)),
            fmt_eur(s.total_floor_cents(game_filter)),
            s.book_ids.len()
        );
    }
    Ok(())
}

fn cmd_blueprint(
    dir: &Path,
    blueprint_id: u64,
    game_filter: Option<u16>,
    jobs: usize,
    json_out: bool,
) -> Result<(), String> {
    let started = Instant::now();
    let listings =
        seller_index::query_blueprint(dir, blueprint_id, game_filter, jobs).map_err(|e| e.to_string())?;
    if json_out {
        let mut out = std::io::stdout().lock();
        serde_json::to_writer_pretty(&mut out, &listings).map_err(|e| e.to_string())?;
        out.write_all(b"\n").map_err(|e| e.to_string())?;
        return Ok(());
    }
    println!(
        "blueprint={blueprint_id} listings={} ({:.1} ms)",
        listings.len(),
        started.elapsed().as_secs_f64() * 1000.0
    );
    for l in &listings {
        println!(
            "{:>10} {:>2}x [{} / {} / foil={}] {} ({}) hub={}",
            fmt_eur(l.unit_cents),
            l.quantity,
            l.condition,
            l.language,
            l.foil,
            l.username,
            l.country_code,
            l.can_sell_via_hub
        );
    }
    Ok(())
}

fn cmd_pg_copy(dir: &Path, snapshot_date: &str) -> Result<(), String> {
    let idx = seller_index::load_index_file(&dir.join(SELLER_INDEX_FILE))
        .map_err(|e| format!("{e} (run `ctbook index {}` first)", dir.display()))?;
    let stdout = std::io::stdout();
    let mut writer = BufWriter::new(stdout.lock());
    seller_index::write_pg_copy_tsv(&idx, snapshot_date, &mut writer)
        .map_err(|e| e.to_string())?;
    writer.flush().map_err(|e| e.to_string())
}

fn encode(input: &str, output: &str, quality: u32) -> Result<(), String> {
    let book = ctbook::read_json_book(Path::new(input)).map_err(|e| e.to_string())?;
    let file = ctbook::write(&book, quality).map_err(|e| e.to_string())?;
    ctbook::write_atomic(Path::new(output), &file).map_err(|e| e.to_string())
}

fn sellers_next_to(book: &Path) -> PathBuf {
    book.parent()
        .unwrap_or_else(|| Path::new("."))
        .join(SELLERS_FILE)
}

fn decode(input: &str) -> Result<(), String> {
    let bytes = std::fs::read(input).map_err(|e| e.to_string())?;
    let header = ctbook::read_header(&bytes).map_err(|e| e.to_string())?;
    let book = if header.needs_sellers {
        let sellers =
            Sellers::load(&sellers_next_to(Path::new(input))).map_err(|e| e.to_string())?;
        ctbook::read_with_sellers(&bytes, &sellers)
    } else {
        ctbook::read(&bytes)
    }
    .map_err(|e| e.to_string())?;
    let mut out = std::io::stdout().lock();
    serde_json::to_writer(&mut out, &book).map_err(|e| e.to_string())?;
    out.write_all(b"\n").map_err(|e| e.to_string())
}

fn stats(paths: &[String], quality: u32) -> Result<(), String> {
    println!("name\tgz_bytes\tjson_bytes\tdoc_bytes\tctb_bytes\tparse_s\tencode_s\tbrotli_s\tdecode_s\tround_trip");
    let sellers = RwLock::new(Sellers::in_memory());
    let mut total = [0f64; 8];
    let mut failed = false;
    for path in paths {
        let gz = std::fs::metadata(path).map_err(|e| e.to_string())?.len() as f64;
        let started = Instant::now();
        let book = ctbook::read_json_book(Path::new(path)).map_err(|e| e.to_string())?;
        let parse = started.elapsed().as_secs_f64();
        let json = serde_json::to_vec(&book).map_err(|e| e.to_string())?;
        let started = Instant::now();
        let doc = ctbook::encode_doc(&book).map_err(|e| e.to_string())?;
        let encode = started.elapsed().as_secs_f64();
        let started = Instant::now();
        let file =
            ctbook::write_with_sellers(&book, quality, &sellers).map_err(|e| e.to_string())?;
        let brotli = (started.elapsed().as_secs_f64() - encode).max(0.0);
        let started = Instant::now();
        let back = ctbook::read_with_sellers(&file, &sellers.read().unwrap())
            .map_err(|e| e.to_string())?;
        let decode = started.elapsed().as_secs_f64();
        let ok = serde_json::to_vec(&back).map_err(|e| e.to_string())? == json;
        failed |= !ok;
        let row = [
            gz,
            json.len() as f64,
            doc.len() as f64,
            file.len() as f64,
            parse,
            encode,
            brotli,
            decode,
        ];
        for (a, b) in total.iter_mut().zip(row) {
            *a += b;
        }
        let name = Path::new(path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(path);
        println!(
            "{name}\t{:.0}\t{:.0}\t{:.0}\t{:.0}\t{parse:.2}\t{encode:.2}\t{brotli:.2}\t{decode:.2}\t{}",
            row[0], row[1], row[2], row[3],
            if ok { "OK" } else { "MISMATCH" }
        );
    }
    if paths.len() > 1 {
        let sellers_bytes: usize = {
            let dict = sellers.read().unwrap();
            (0..dict.len() as u64)
                .filter_map(|i| dict.get(i))
                .map(|b| b.len() + 1)
                .sum()
        };
        let ratio = if total[0] > 0.0 {
            (total[3] + sellers_bytes as f64) / total[0]
        } else {
            0.0
        };
        println!(
            "TOTAL\t{:.0}\t{:.0}\t{:.0}\t{:.0}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\tratio={ratio:.3} sellers={sellers_bytes}",
            total[0], total[1], total[2], total[3], total[4], total[5], total[6], total[7]
        );
    }
    if failed {
        return Err("round-trip mismatch".into());
    }
    Ok(())
}

#[derive(Default)]
struct Tally {
    converted: AtomicU64,
    already: AtomicU64,
    failed: AtomicU64,
    gz_bytes: AtomicU64,
    ctb_bytes: AtomicU64,
}

enum Outcome {
    Converted { gz: u64, ctb: u64 },
    Already { gz: u64, ctb: u64 },
}

fn convert_one(
    gz: &Path,
    sellers: &RwLock<Sellers>,
    quality: u32,
    delete: bool,
) -> Result<Outcome, String> {
    let name = gz.file_name().and_then(|s| s.to_str()).unwrap_or("?");
    let Some(stem) = name.strip_suffix(".json.gz") else {
        return Err(format!("{name}: expected .json.gz"));
    };
    let ctb = gz.with_file_name(format!("{stem}.ctb"));
    let gz_len = std::fs::metadata(gz).map_err(|e| format!("{name}: {e}"))?.len();
    let book = ctbook::read_json_book(gz).map_err(|e| format!("unreadable: {e}"))?;
    let expected = serde_json::to_vec(&book).map_err(|e| e.to_string())?;
    let verify = |path: &Path| -> Result<u64, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let back = ctbook::read_with_sellers(&bytes, &sellers.read().unwrap())
            .map_err(|e| e.to_string())?;
        if serde_json::to_vec(&back).map_err(|e| e.to_string())? != expected {
            return Err(format!("{}: MISMATCH", path.display()));
        }
        Ok(bytes.len() as u64)
    };
    let (outcome, ctb_len) = if ctb.exists() {
        let len = verify(&ctb).map_err(|e| format!("{e} (existing .ctb kept, .json.gz kept)"))?;
        ("already", len)
    } else {
        let file = ctbook::write_with_sellers(&book, quality, sellers)
            .map_err(|e| format!("{name}: {e}"))?;
        drop(book);
        ctbook::write_atomic(&ctb, &file).map_err(|e| format!("{}: {e}", ctb.display()))?;
        match verify(&ctb) {
            Ok(len) => ("converted", len),
            Err(error) => {
                let _ = std::fs::remove_file(&ctb);
                return Err(format!("{error} (.ctb removed, .json.gz kept)"));
            }
        }
    };
    if delete {
        std::fs::remove_file(gz).map_err(|e| format!("{name}: {e}"))?;
    }
    Ok(match outcome {
        "converted" => Outcome::Converted {
            gz: gz_len,
            ctb: ctb_len,
        },
        _ => Outcome::Already {
            gz: gz_len,
            ctb: ctb_len,
        },
    })
}

fn convert(paths: &[String], quality: u32, jobs: usize, delete: bool) -> Result<(), String> {
    let mut folders: BTreeMap<PathBuf, Vec<PathBuf>> = BTreeMap::new();
    for path in paths {
        let path = PathBuf::from(path);
        let folder = path.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
        folders.entry(folder).or_default().push(path);
    }
    let mut any_failed = false;
    for (folder, books) in folders {
        let started = Instant::now();
        let sellers_path = folder.join(SELLERS_FILE);
        let sellers = RwLock::new(Sellers::open(&sellers_path).map_err(|e| e.to_string())?);
        let queue = Mutex::new(books.into_iter());
        let tally = Tally::default();
        std::thread::scope(|scope| {
            for _ in 0..jobs {
                scope.spawn(|| loop {
                    let Some(gz) = queue.lock().unwrap().next() else {
                        return;
                    };
                    match convert_one(&gz, &sellers, quality, delete) {
                        Ok(Outcome::Converted { gz, ctb }) => {
                            tally.converted.fetch_add(1, Ordering::Relaxed);
                            tally.gz_bytes.fetch_add(gz, Ordering::Relaxed);
                            tally.ctb_bytes.fetch_add(ctb, Ordering::Relaxed);
                        }
                        Ok(Outcome::Already { gz, ctb }) => {
                            tally.already.fetch_add(1, Ordering::Relaxed);
                            tally.gz_bytes.fetch_add(gz, Ordering::Relaxed);
                            tally.ctb_bytes.fetch_add(ctb, Ordering::Relaxed);
                        }
                        Err(error) => {
                            tally.failed.fetch_add(1, Ordering::Relaxed);
                            eprintln!("ctbook convert: {error}");
                        }
                    }
                });
            }
        });
        let in_memory = sellers.into_inner().unwrap();
        let on_disk = Sellers::load(&sellers_path).map_err(|e| e.to_string())?;
        let same = on_disk.len() == in_memory.len()
            && (0..in_memory.len() as u64).all(|i| on_disk.get(i) == in_memory.get(i));
        if !same {
            return Err(format!(
                "{}: dictionary on disk differs from memory",
                sellers_path.display()
            ));
        }
        let failed = tally.failed.load(Ordering::Relaxed);
        any_failed |= failed > 0;
        let sellers_bytes = std::fs::metadata(&sellers_path)
            .map(|m| m.len())
            .unwrap_or(0);
        println!(
            "{}\tconverted {}\talready {}\tfailed {failed}\tjson.gz {} B\tctb {} B\tsellers {} records {sellers_bytes} B\t{:.0} s",
            folder.display(),
            tally.converted.load(Ordering::Relaxed),
            tally.already.load(Ordering::Relaxed),
            tally.gz_bytes.load(Ordering::Relaxed),
            tally.ctb_bytes.load(Ordering::Relaxed),
            on_disk.len(),
            started.elapsed().as_secs_f64()
        );
    }
    if any_failed {
        return Err("some books were not converted (their .json.gz is kept)".into());
    }
    Ok(())
}
