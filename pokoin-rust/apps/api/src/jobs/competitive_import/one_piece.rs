//! The One Piece site: the API sends events and results, but a big event's lists are
//! only on `https://onepiece.limitlesstcg.com`, as HTML. There is no HTML parser in
//! this workspace, so this reads the two attributes it needs — `data-id` and
//! `data-count` of `div.decklist-card` — and the column heading above it, carefully:
//! a `data-id` of a tag that is not a card is not a card, and a heading count is not
//! part of a section name.
use super::api::Client;
use super::rows;
use super::store;
use anyhow::Result;
use sqlx::PgPool;

/// A card of a list page: `class="decklist-card"`, in a `div` tag of its own.
const CARD: &str = "class=\"decklist-card\"";
/// The heading of a column: `Leader`, `Character (46)`.
const HEADING: &str = "class=\"decklist-column-heading\">";
/// The name of a card, in the text after its attribute.
const NAME: &str = "class=\"card-name\">";
/// A tag is short; this is the most of a page read for one.
const TAG: usize = 400;
/// A name follows its card by a few lines, not by a page.
const NEAR: usize = 600;
const NOTHING: &str = "cards";

/// A UTF-8-safe slice of at most `max_bytes` starting at `start`.
fn slice_near(page: &str, start: usize, max_bytes: usize) -> &str {
    let Some(tail) = page.get(start..) else {
        return "";
    };
    let mut end = max_bytes.min(tail.len());
    while end > 0 && !tail.is_char_boundary(end) {
        end -= 1;
    }
    &tail[..end]
}

/// The value of an attribute of a tag, quoted with `"` or `'`. Nothing when the tag
/// does not carry it, so a missing count is not read as another one's.
fn attribute(tag: &str, key: &str) -> Option<String> {
    let mut at = 0;
    while let Some(found) = tag[at..].find(key) {
        let pos = at + found;
        let boundary = pos == 0
            || tag.as_bytes()[pos - 1].is_ascii_whitespace()
            || tag.as_bytes()[pos - 1] == b'<';
        let start = pos + key.len();
        at = start;
        if !boundary {
            continue;
        }
        let rest = tag.get(start..)?;
        let (quote, rest) = if let Some(after) = rest.strip_prefix("=\"") {
            ('"', after)
        } else if let Some(after) = rest.strip_prefix("='") {
            ('\'', after)
        } else {
            continue;
        };
        let end = rest.find(quote)?;
        return rest.get(..end).map(str::to_string);
    }
    None
}

/// The text that follows an attribute or a tag, up to the next `<`.
fn text(page: &str, from: usize, needle: &str, limit: usize) -> Option<String> {
    let window = slice_near(page, from, limit);
    let at = window.find(needle)? + needle.len();
    let end = window[at..].find('<')?;
    let found = window[at..at + end].trim();
    (!found.is_empty()).then(|| entities(found))
}

/// The handful of entities a Limitless page writes for a card name.
fn entities(text: &str) -> String {
    const SOME: [(&str, &str); 7] = [
        ("&amp;", "&"),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&apos;", "'"),
        ("&nbsp;", " "),
    ];
    let mut out = text.to_string();
    for (from, to) in SOME {
        out = out.replace(from, to);
    }
    out.trim().to_string()
}

/// Where a section begins: the last heading above this card.
fn section(page: &str, card: usize) -> String {
    let above = page.get(..card).unwrap_or(page);
    let Some(at) = above.rfind(HEADING) else {
        return NOTHING.to_string();
    };
    let rest = above.get(at + HEADING.len()..).unwrap_or_default();
    let end = rest.find('<').unwrap_or(rest.len());
    let words = rest[..end].trim();
    // `Character (46)` is the section `character`; a count is not a name.
    let bare = words.split('(').next().unwrap_or(words).trim();
    let slug = rows::slug(bare);
    if slug.is_empty() {
        NOTHING.to_string()
    } else {
        slug
    }
}

/// A card id of the site: `OP11-041`, `EB03-053`. A bare number is some element's
/// index, and a menu link (`OP18-THE`, `EB05-ONE`) has no digit in its number.
fn id_of(text: &str) -> bool {
    let Some((set, num)) = text.split_once('-') else {
        return false;
    };
    !set.is_empty()
        && !num.is_empty()
        && text.len() <= 24
        && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && num.bytes().any(|b| b.is_ascii_digit())
}

/// The enclosing `<div ...>` opening tag around a `class="decklist-card"` match.
fn div_tag(page: &str, class_at: usize) -> Option<(usize, &str)> {
    let open = page.get(..class_at)?.rfind('<')?;
    let raw = slice_near(page, open, TAG);
    let close = raw.find('>')?;
    let tag = &raw[..=close];
    let lower = tag.get(..4)?.to_ascii_lowercase();
    (lower == "<div" && tag.as_bytes().get(4).is_some_and(u8::is_ascii_whitespace))
        .then_some((open, tag))
}

/// The cards of one list page, in the order the page holds them.
pub(super) fn cards(page: &str) -> Vec<rows::Card> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(found) = page[at..].find(CARD) {
        let class_at = at + found;
        at = class_at + CARD.len();
        let Some((open, tag)) = div_tag(page, class_at) else {
            continue;
        };
        let Some(id) = attribute(tag, "data-id") else {
            continue;
        };
        let id = id.trim().to_uppercase();
        if !id_of(&id) {
            continue;
        }
        let count = attribute(tag, "data-count")
            .and_then(|count| count.trim().parse::<f64>().ok())
            .filter(|count| *count > 0.0)
            .unwrap_or(1.0);
        let shown = text(page, open, NAME, NEAR).unwrap_or_default();
        let (set, number) = split(&id);
        let name = named(&shown, &id);
        out.push(rows::Card {
            number: (!number.is_empty()).then(|| number.to_string()),
            set: (!set.is_empty()).then(|| set.to_string()),
            section: section(page, open),
            name: super::super::clipped(if name.is_empty() { &id } else { &name }, 200),
            key: id,
            count,
        });
    }
    out
}

/// `OP11-041` is the card `041` of the set `OP11`: the split is at the first dash, so
/// an id with two of them keeps its number whole.
fn split(id: &str) -> (&str, &str) {
    match id.split_once('-') {
        Some((set, number)) => (set, number),
        None => (id, ""),
    }
}

/// A name the site writes as `Nami (OP11-041)`: the id in brackets is the card, so it
/// is not part of the name.
fn named(text: &str, id: &str) -> String {
    let tail = format!("({id})");
    let stripped = text.trim_end().strip_suffix(tail.as_str()).unwrap_or(text);
    stripped.trim().to_string()
}

/// The lists that still have no cards, one page each, one per second. Stops when the
/// client says so — budget spent or rate refused — and reports lists filled and cards.
pub(super) async fn fill(
    client: &mut Client,
    pool: &PgPool,
    want: &[(String, String)],
    apply: bool,
) -> Result<(usize, usize, bool)> {
    let mut lists = 0;
    let mut written = 0;
    for (list, number) in want {
        let Some(page) = client.one_piece_list(number).await? else {
            if client.stopped().is_some() {
                return Ok((lists, written, true));
            }
            continue;
        };
        let cards = cards(&page);
        if cards.is_empty() {
            continue;
        }
        lists += 1;
        written += store::write_one_piece(pool, list, &cards, apply).await? as usize;
    }
    Ok((lists, written, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape of a real list page, with a heading count, a stray `data-id` on a tag
    /// that is no card, a menu link, an entity in a name and a card with no count.
    const PAGE: &str = r#"<div class="site-news">
      <a href="/cards/eb05-one">EB05</a> • <a href="/cards/op18-the">OP18</a>
    </div>
    <div class="decklist" data-id="1">
    <div class="decklist-cards layout1">
      <div class="decklist-column">
        <div class="decklist-column-heading">Leader</div>
        <div class="decklist-card" data-count="1" data-id="OP11-041" data-variant="0">
          <a class="card-link" href="/cards/OP11-041"><span class="card-count"></span>
          <span class="card-name">Nami (OP11-041)</span></a>
        </div>
      </div>
      <div class="decklist-column">
        <div class="decklist-column-heading">Character (46)</div>
        <div data-id='OP14-102' data-count='4' class="decklist-card">
          <a class="card-link" href="/cards/OP14-102"><span class="card-name">Kumacy (OP14-102)</span></a>
        </div>
      </div>
      <div class="decklist-column">
        <div class="decklist-column-heading">Event (4)</div>
        <div class="decklist-card" data-id="EB03-055" data-lang="en">
          <a class="card-link" href="/cards/EB03-055"><span class="card-name">Raging &quot;Black&quot;</span></a>
        </div>
        <div class="decklist-card" data-id="OP18-THE"><span class="card-name">Menu</span></div>
        <div class="tab" data-id="OP01-001"><span class="card-name">Not a card</span></div>
      </div>
    </div></div>"#;

    #[test]
    fn the_two_attributes_of_a_list_page_are_read() {
        let parsed = cards(PAGE);
        assert_eq!(parsed.len(), 3, "non-card tags and menu ids are ignored");
        let (first, second, third) = (&parsed[0], &parsed[1], &parsed[2]);
        assert_eq!(
            (first.section.as_str(), first.key.as_str()),
            ("leader", "OP11-041")
        );
        assert_eq!((first.name.as_str(), first.count), ("Nami", 1.0));
        assert_eq!(
            (first.set.as_deref(), first.number.as_deref()),
            (Some("OP11"), Some("041"))
        );

        // Attributes before `class` and single quotes work too.
        assert_eq!(
            (second.section.as_str(), second.key.as_str(), second.count),
            ("character", "OP14-102", 4.0)
        );
        assert_eq!(second.name, "Kumacy");

        // Heading `Event (4)` becomes `event`; missing `data-count` defaults to 1.
        assert_eq!(
            (third.section.as_str(), third.key.as_str(), third.count),
            ("event", "EB03-055", 1.0)
        );
        assert_eq!(third.name, "Raging \"Black\"", "entities are decoded");
        assert_eq!(third.number.as_deref(), Some("055"));

        assert!(cards("<div class=\"decklist-card\" data-id=\"1\"></div>").is_empty());
        assert!(cards("<div class=\"decklist-card\" data-id=\"EB05-ONE\"></div>").is_empty());
        assert!(cards("").is_empty());
        assert_eq!(
            attribute("<div data-idx=\"7\" data-count=\"3\">", "data-count").as_deref(),
            Some("3")
        );
        assert_eq!(attribute("<div data-idx=\"7\">", "data-id"), None);
        assert_eq!(split("P0-01-01"), ("P0", "01-01"));
        assert_eq!(named("Kumacy (OP14-102)", "OP14-102"), "Kumacy");
        assert_eq!(named("Alph-d", "OP14-102"), "Alph-d");
    }
}
