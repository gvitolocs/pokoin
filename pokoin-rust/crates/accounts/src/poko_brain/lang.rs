//! Which language a message is written in.
//!
//! Poko answers in whatever language it feels like unless it is told, which is the reported
//! fault: an Italian question coming back in English. Detection here is a fixed word list plus
//! the letters one alphabet carries, so it costs nothing, never reaches the network, and can be
//! read and corrected in this file.
//!
//! A message that does not say (`ok`, a number, a bare card name) returns `None` rather than a
//! guess, so it cannot move the conversation's language on its own. Nothing is done on a `None`:
//! a language is claimed only on the evidence below, never on an assumption.
//!
//! Scope, named where it is bounded: the word lists below cover the languages a member is known
//! to write in. Relatives are read as relatives — see [`GROUPS`]. A language of a group has to lead
//! every other language of that group by more than an unrelated rival needs, because its shared
//! words are the sister language's words too; a message built from shared words alone claims
//! nothing and the turn keeps the language the member last typed.

use std::collections::HashSet;

use super::Turn;

/// A language the assistant can be asked to answer in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lang {
    En,
    It,
    De,
    Fr,
    Es,
    Da,
    Nl,
    Pt,
    Pl,
    Sv,
    Fi,
    No,
}

impl Lang {
    /// The language's name, as the model is told it.
    fn name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::It => "Italian",
            Lang::De => "German",
            Lang::Fr => "French",
            Lang::Es => "Spanish",
            Lang::Da => "Danish",
            Lang::Nl => "Dutch",
            Lang::Pt => "Portuguese",
            Lang::Pl => "Polish",
            Lang::Sv => "Swedish",
            Lang::Fi => "Finnish",
            Lang::No => "Norwegian",
        }
    }

    /// The two-letter code the turn is logged under.
    pub(crate) fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::It => "it",
            Lang::De => "de",
            Lang::Fr => "fr",
            Lang::Es => "es",
            Lang::Da => "da",
            Lang::Nl => "nl",
            Lang::Pt => "pt",
            Lang::Pl => "pl",
            Lang::Sv => "sv",
            Lang::Fi => "fi",
            Lang::No => "no",
        }
    }

    /// The line pinned in front of the model on every turn.
    pub(crate) fn pin(self) -> String {
        format!(
            "Answer in {}. Card names, set names and numbers stay exactly as they are.",
            self.name()
        )
    }

    /// The line pinned on the single retry taken when an answer came back in another language.
    /// The card directive is named because the handler reads that line to attach cards: a rewrite
    /// that drops it loses the pictures even though the text is now right.
    pub(crate) fn retry_pin(self) -> String {
        format!(
            "Rewrite the answer above entirely in {}. Keep every card name, set name, price and \
             number unchanged, and translate none of them. Copy the [[cards: …]] line exactly as \
             it stands, with the same ids. Do not answer in any other language.",
            self.name()
        )
    }
}

/// The openings of the text the server writes where the member's words would be: the stand-in
/// question for a turn that carries only a chosen card or a photo, and the headers of the context
/// blocks the same turn sends. None of it is the member's choice of language.
///
/// The web handlers build the stand-in questions (`handlers/poko_chat.rs`,
/// `handlers/poko_bot_chat.rs`), `domain/poko_chat.rs` the card, photo and directive blocks,
/// `domain/scan_chat_context.rs` the Scan Desk block, `domain/personal_context.rs` the account
/// block, and `market/src/poko-chat.js` the placeholder labels a client can put in the text field
/// for a turn that carried only attachments. Each of those writers has to keep the opening it wrote
/// stable: a new opening here is a message this file reads as typed, and a changed one there makes
/// this file read the server's English as the member's.
const SERVER_INSTRUCTIONS: &[&str] = &[
    "The attached photo was identified with multi-card search",
    "What can you tell me about the attached photo?",
    "Tell me about the attached card",
    "Quote Pokoin sold median, current asks, and liquidity for",
    "Multi-card search of the attached photo",
    "Operator directive for this turn:",
    "Attached cards:",
    "Attached photos (",
    "Photo attached",
    "Card attached",
    "Seller's active Scan Desk batch",
    "Personal marketplace context",
];

/// True when the text is an instruction the server wrote and nothing else: it opens with one of
/// those lines and carries no other language than English. A member's own words after the opening
/// make it a typed message again.
///
/// The server's own links are read as links: the path of a photo address spells words, and they
/// would otherwise decide the language of a turn the member wrote nothing in.
pub(crate) fn server_filled(text: &str) -> bool {
    let trimmed = text.trim_start();
    let opens_like_server = SERVER_INSTRUCTIONS
        .iter()
        .any(|opening| trimmed.starts_with(opening));
    opens_like_server && !matches!(detect(&without_links(trimmed)), Some(lang) if lang != Lang::En)
}

/// The text with every link in it taken out, word by word.
fn without_links(text: &str) -> String {
    text.split_whitespace()
        .filter(|token| !token.contains("://") && !token.starts_with("www."))
        .collect::<Vec<&str>>()
        .join(" ")
}

/// Words that name a marketplace, a currency or the product itself: they say nothing about the
/// language a message is written in.
const NEUTRAL: &str =
    "cardmarket cardtrader tcgplayer tradingcardplayer pokoin pkm pkn eur usd gbp jpy ok ebay";

/// One language's evidence. `hello` is a greeting short enough to stand on its own, `strong`
/// words belong to that language only, `light` words are common in it, and `letters` are
/// characters its alphabet carries.
struct Cue {
    lang: Lang,
    hello: &'static str,
    strong: &'static str,
    light: &'static str,
    letters: &'static str,
}

const CUES: &[Cue] = &[
    Cue {
        lang: Lang::En,
        hello: "hello hi please thanks thank",
        strong: "what which why when where how much many would could should the your you with \
                 about there they than best cheapest worth does",
        light: "and for is are was were do can of to in it have has not get sell buy sold price \
                prices list cards card some from will just now",
        letters: "",
    },
    Cue {
        lang: Lang::It,
        hello: "ciao grazie prego salve",
        strong: "quanto quanti quante prezzo prezzi carta carte realistiche vorrei potresti posso \
                 perche perché anche allora molto molta pochi poche poco poca miei mie mio mia \
                 sono come più meno questa questo questi queste quello quella vale costa costano \
                 vendita vendite venduto comprare vendere elenco mazzo spedizione controllare oggi \
                 basso bassa",
        light: "il lo gli le che non per su sui con una di del della dello nella nell dalla sul \
                sulla nel tua tuo tuoi puoi posso sta stato stata",
        letters: "ìò",
    },
    Cue {
        lang: Lang::De,
        hello: "hallo danke bitte guten",
        strong: "was wie warum wann wo nicht und ist fur für mit mein meine dein karte karten \
                 preis preise kostet kosten kaufen verkaufen wieviel viele beste billigste diese \
                 dieser werde gerne",
        light: "der die das den dem ein eine auf von zu im es",
        letters: "äöüß",
    },
    Cue {
        lang: Lang::Fr,
        hello: "bonjour merci salut",
        strong: "quoi quel quelle quels pourquoi quand comment combien pour avec sans est pas je \
                 tu vous mon ma mes prix carte cartes suis peux peut aussi très moins plusieurs \
                 cette dans sur acheter vendre vendu beaucoup pourrais pourriez",
        light: "le la les un une de du des ne que il se au",
        letters: "œ",
    },
    Cue {
        lang: Lang::Es,
        hello: "hola gracias",
        strong: "cuanto cuánto cuantos cuales porque como puedo puedes podrias precio precios \
                 carta cartas tarjeta tarjetas tambien mucho mucha poco mío mia son esta está \
                 vender comprar vendido cual barato caro envío cuesta cuestan donde",
        light: "el los las por para con una un de se mi es al",
        letters: "ñ¿",
    },
    Cue {
        lang: Lang::Da,
        hello: "hej tak",
        strong: "hvad hvordan hvorfor ikke med min mine mitt mit pris priser kort købe sælge \
                 sælger solgt meget mye lige kan jeg hvilken hvilke koster koste billigst \
                 billigste dette denne hvor salg",
        light: "den det de er at og på en et du til for nu her markedet",
        letters: "æøå",
    },
    Cue {
        lang: Lang::Nl,
        hello: "hallo dag dank graag",
        strong: "wat hoe waarom wanneer waar niet mijn prijs prijzen kaart kaarten verkopen \
                gekocht veel kunnen kun welke eigenlijk deze nog wel geen huidige verkoop",
        light: "de het een van voor met is ben op in en je",
        letters: "",
    },
    Cue {
        lang: Lang::Pt,
        hello: "obrigado obrigada valeu",
        strong: "quanto quanta quais porque como posso pode preço carta cartas cartões vale quero \
                 muito muita pouco meu minha esta está vender comprado comprar vendido você não \
                 barato caro frete custa custam vejo onde histórico historico vendas venda",
        light: "os as de do da um uma para com em que aos nas a o",
        letters: "õã",
    },
    Cue {
        lang: Lang::Pl,
        hello: "czesc cześć dziekuje dziękuję prosze proszę",
        strong: "czy jak dlaczego kiedy gdzie nie jest jestem dla moj moja moje cena ceny kart \
                 karty karta kupić sprzedaż dużo ile ktory ktora ktore mam mog możesz kosztuje \
                 kosztuja najtańszy obecnie tutaj",
        light: "to ze że na sie się oraz ta ten",
        letters: "łąężźśćó",
    },
    Cue {
        lang: Lang::Sv,
        hello: "hej tack",
        strong: "vad hur varför nar när inte min mitt mina priser kort korta sälja köp köpte \
                 mycket kan jag vilken vilka kostar kosta billigaste detta denna bästa salg här \
                 egentligen",
        light: "och det den de ar är på en ett för du nu",
        letters: "å",
    },
    Cue {
        lang: Lang::Fi,
        hello: "hei kiitos",
        strong: "miten mika mikä miksi milloin missa missä mitka ketkä en ei ovat minun hinta \
                 kortin korti kortit myydä osta ostaa paljon voin voit halpa kallein tama tämä \
                 nyt yhteensä",
        light: "ja se han hän tai",
        letters: "äö",
    },
    Cue {
        lang: Lang::No,
        hello: "hei hallo",
        strong: "hva hvordan hvorfor ikke med min mitt mine pris priser kort kjøpe kjøper selger \
                 selge solgt salg mye meget kan jeg dere hvilken hvilke koster koste billigst \
                 billigste dette denne hvor er",
        light: "og det de er å på en ett for nu her du markedet nå",
        letters: "æøå",
    },
];

/// The score a message must reach to be called a language, so one shared word is not enough.
/// Three is "a sentence in this language", not "a noun it happens to share with another".
const MIN_SCORE: usize = 3;
const HELLO_SCORE: usize = 3;
const STRONG_SCORE: usize = 2;
/// A couple of accented letters in a product name is not a language either. They count toward a
/// language the message also writes a word of, and the cap sits below the score a message needs.
const LETTER_CAP: usize = 2;

/// The lead the top score must have over the runner-up for the message to claim a language. One is the
/// smallest lead that is not a tie, and rejecting the tie is the whole job: a message the lists score
/// level is the coin flip the reports name, and a level score has to claim nothing.
///
/// For the relatives of a [`GROUPS`] the tie rule is not enough, because a shared word there is the
/// common case rather than an accident, and they answer to `GROUP_LEAD` on top of this. Raising this
/// lead to two changes nothing the group rule has not already settled: every message the tests commit
/// to that claims a language leads the rest of the field by at least two, and the one that reads a
/// point apart — `¿Mejor vender o guardar?`, Portuguese 3 against Spanish 2 — is refused by the group
/// rule on its own. One stays because it is the smallest lead that is not a tie, and between two
/// languages that share no list a single point is a word the member wrote rather than a borrowed one.
const MIN_LEAD: usize = 1;

/// Languages a member writes whose word lists cover largely the same vocabulary: Italian, Spanish
/// and Portuguese share their market nouns, Danish, Swedish and Norwegian their articles,
/// prepositions and possessives. German and Dutch are not grouped: their lists disagree on nearly
/// every word, so a shared point there is rare enough for `MIN_LEAD`.
///
/// Inside a group, sharing a word is not evidence of which language was meant. The lists are kept
/// level on purpose — a market word a group's languages spell alike is carried by each of them at
/// the same weight, so it cannot move one score apart from another — and what is left to decide is
/// the evidence a language has on its own.
const GROUPS: &[&[Lang]] = &[
    &[Lang::It, Lang::Es, Lang::Pt],
    &[Lang::Da, Lang::Sv, Lang::No],
];

/// The lead a language needs over every language of its own group, on top of the ordinary `MIN_LEAD`
/// over the rest of the field. Two is the number the tables answer to once the shared market words are
/// level: a message made of those words alone lands on a tie (`Pris?`, `Salg?`, `Vender esta carta?`
/// all claim nothing), and one word a language has on its own breaks it (`Quanto custa?` on `custa`,
/// `Hva koster kortet?` on `hva`). Three was tried and is too much: it leaves all four of those reads
/// unclaimed, plus `Quero vender esta carta?` and `Kan du kjøpe kortet mitt?`, and in every one of them
/// the evidence is a word the sister languages do not write.
const GROUP_LEAD: usize = 2;

/// The group a language belongs to, if it belongs to one.
fn group_of(lang: Lang) -> Option<&'static [Lang]> {
    GROUPS.iter().find(|group| group.contains(&lang)).copied()
}

/// A message whose evidence is only this many words is too short to reach `MIN_SCORE`: `Prezzo?` is
/// one word and it is Italian. Counted here are the words that were evidence for some language — a
/// card name, a marketplace name and a word no list knows do not make a message long — so the bar
/// follows what the member actually wrote rather than how much space it took. The bar those messages
/// answer to is `MIN_SCORE_SHORT`, and only theirs: the lead rules still apply, so a two-word message
/// whose words belong to two languages equally is still unclaimed.
const SHORT_MESSAGE_WORDS: usize = 3;
const MIN_SCORE_SHORT: usize = 2;

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphabetic())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn scores(text: &str, ignore: &HashSet<String>) -> Vec<(Lang, usize)> {
    let words = words(text);
    let mut scored = Vec::new();
    for cue in CUES {
        let mut score = 0usize;
        for word in &words {
            if ignore.contains(word) || knows(NEUTRAL, word) {
                continue;
            }
            if knows(cue.hello, word) {
                score += HELLO_SCORE;
            } else if knows(cue.strong, word) {
                score += STRONG_SCORE;
            } else if knows(cue.light, word) {
                score += 1;
            }
        }
        if score == 0 {
            continue;
        }
        // Diacritics corroborate a language the message also writes a word of. On their own they
        // belong to a card name or an artist name, which the member did not choose to write in. The
        // words set aside with `ignore` are quoted material, so the accents inside them go too.
        score += words
            .iter()
            .filter(|word| !ignore.contains(word.as_str()) && !knows(NEUTRAL, word))
            .flat_map(|word| word.chars())
            .filter(|c| cue.letters.contains(*c))
            .count()
            .min(LETTER_CAP);
        scored.push((cue.lang, score));
    }
    scored.sort_by_key(|(_, score)| std::cmp::Reverse(*score));
    scored
}

fn knows(list: &str, word: &str) -> bool {
    list.split_whitespace().any(|known| known == word)
}

/// The language a message is written in, or `None` when it does not say.
pub(crate) fn detect(text: &str) -> Option<Lang> {
    detect_ignoring(text, &HashSet::new())
}

/// The same, discounting words the member already used: a card name, set name or marketplace
/// spelled like another language is quoted material, not evidence about the reply.
pub(crate) fn detect_ignoring(text: &str, ignore: &HashSet<String>) -> Option<Lang> {
    let scored = scores(text, ignore);
    let (lang, top) = *scored.first()?;
    let runner_up = scored.get(1).map(|(_, score)| *score).unwrap_or(0);
    // The score bar is the one that fits a message short enough to have no room for evidence.
    let bar = match scored_words(text, ignore) {
        n if n <= SHORT_MESSAGE_WORDS => MIN_SCORE_SHORT,
        _ => MIN_SCORE,
    };
    if top < bar || top < runner_up + MIN_LEAD {
        return None;
    }
    // The group rule is the one that reads a shared vocabulary as no evidence: the top language has
    // to lead every language of its own group, not merely lead the field.
    if let Some(group) = group_of(lang) {
        if scored
            .iter()
            .filter(|(other, _)| *other != lang && group.contains(other))
            .any(|(_, other_score)| top < other_score + GROUP_LEAD)
        {
            return None;
        }
    }
    Some(lang)
}

/// How many words of the message were evidence for some language, which is what decides whether the
/// message is short. A card name, a marketplace name and a word no list knows are not the member
/// writing at length, so they do not raise the bar: `Prezzo?` is one word of evidence.
fn scored_words(text: &str, ignore: &HashSet<String>) -> usize {
    words(text)
        .into_iter()
        .filter(|word| !ignore.contains(word.as_str()) && !knows(NEUTRAL, word))
        .filter(|word| {
            CUES.iter().any(|cue| {
                knows(cue.hello, word) || knows(cue.strong, word) || knows(cue.light, word)
            })
        })
        .count()
}

/// The words of a message, to hand to `detect_ignoring`.
pub(crate) fn message_words(text: &str) -> HashSet<String> {
    words(text).into_iter().collect()
}

/// The language this turn must answer in, or `None` when nothing in the conversation says.
///
/// `None` is an answer of its own and the caller has to treat it as one: nothing is pinned, nothing
/// is checked and no call is spent on a rewrite. The alternative — answering in English because
/// English was never ruled out — replaces a correct answer with a wrong one whenever the member
/// wrote something the lists above do not cover. Only the member's own turns count: an answer the
/// assistant gave in another language is not a request to keep going in it.
pub(crate) fn reply_lang(current: &str, history: &[Turn]) -> Option<Lang> {
    if !server_filled(current) {
        if let Some(lang) = detect(current) {
            return Some(lang);
        }
    }
    for turn in history.iter().rev() {
        if !turn.role.trim().eq_ignore_ascii_case("user") || server_filled(&turn.text) {
            continue;
        }
        if let Some(lang) = detect(&turn.text) {
            return Some(lang);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(role: &str, text: &str) -> Turn {
        Turn {
            role: role.to_string(),
            text: text.to_string(),
        }
    }

    #[test]
    fn detects_the_supported_languages() {
        let cases = [
            ("How much is Ampharos ex on Cardmarket right now?", Lang::En),
            (
                "Quanto costa Ampharos ex su Cardmarket in questo momento?",
                Lang::It,
            ),
            (
                "Was kostet die Pikachu Karte gerade auf dem Markt?",
                Lang::De,
            ),
            (
                "Combien coute cette carte en ce moment sur le marche?",
                Lang::Fr,
            ),
            (
                "¿Cuánto cuesta esta carta ahora mismo en la tienda?",
                Lang::Es,
            ),
            (
                "Hvad koster det her kort lige nu egentlig på markedet?",
                Lang::Da,
            ),
            ("Wat kost deze kaart nu eigenlijk op de site?", Lang::Nl),
            (
                "Quanto custa esta carta agora mesmo, por aqui, obrigado?",
                Lang::Pt,
            ),
            (
                "Ile kosztuje teraz ta karta na rynku, czy jest tanio?",
                Lang::Pl,
            ),
            (
                "Vad kostar det här kortet egentligen just nu hos er?",
                Lang::Sv,
            ),
            ("Hva koster kortet mitt på markedet nå, egentlig?", Lang::No),
            (
                "Mikä tämän kortin hinta on juuri nyt yhteensä kaikkiaan?",
                Lang::Fi,
            ),
        ];
        for (text, lang) in cases {
            assert_eq!(
                detect(text),
                Some(lang),
                "detect({text}) should read as {lang:?}"
            );
        }
    }

    #[test]
    fn a_short_greeting_still_says_its_language() {
        assert_eq!(detect("ciao"), Some(Lang::It));
    }

    #[test]
    fn a_message_that_does_not_say_a_language_claims_none() {
        for text in ["ok", "20", "20 PKN", "Ampharos ex", "carta", "3.20 EUR"] {
            assert_eq!(detect(text), None, "detect({text}) should stay unknown");
        }
    }

    #[test]
    fn market_names_do_not_move_the_language() {
        let question = "Quanto vale Ampharos ex su Cardmarket e TCGplayer, prezzo più basso?";
        assert_eq!(detect(question), Some(Lang::It));
    }

    #[test]
    fn an_english_question_with_a_foreign_loanword_stays_english() {
        let question = "Which carte realistiche have the best spread right now?";
        assert_eq!(detect(question), Some(Lang::En));
    }

    #[test]
    fn the_conversation_language_follows_the_latest_message_that_has_one() {
        let history = vec![
            turn("user", "Ciao! Puoi controllare il prezzo di questa carta?"),
            turn(
                "assistant",
                "Il prezzo più basso è 240 PKN su tre inserzioni.",
            ),
        ];
        assert_eq!(reply_lang("ok", &history), Some(Lang::It));
        assert_eq!(reply_lang("And the sold price?", &history), Some(Lang::En));
        assert_eq!(reply_lang("ok", &[]), None);
    }

    #[test]
    fn an_answer_quoting_the_members_own_words_still_reads_its_language() {
        let question = "Il mazzo Sword and Shield quanto vale oggi?";
        let ignore = message_words(question);
        let reply = "Sword and Shield: il mazzo costa poco, sui 40 PKN in vendita.";
        assert_eq!(detect_ignoring(reply, &ignore), Some(Lang::It));
    }

    #[test]
    fn the_pinned_line_names_the_language() {
        assert!(Lang::It.pin().contains("Italian"));
        assert!(Lang::It.retry_pin().contains("Italian"));
    }

    #[test]
    fn the_retry_asks_for_a_rewrite_that_keeps_the_card_line() {
        let pin = Lang::It.retry_pin();
        assert!(pin.contains("[[cards:"), "{pin}");
        assert!(pin.contains("exactly"), "{pin}");
    }

    /// A turn with only a card or a photo in it carries the server's own English question. The
    /// language has to come from what the member typed before.
    #[test]
    fn a_turn_that_holds_only_the_servers_question_keeps_the_members_language() {
        let history = vec![turn(
            "user",
            "Ciao! Puoi controllare il prezzo di questa carta?",
        )];
        for instruction in [
            "Tell me about the attached card with Pokoin sold/ask/liquidity analytics first.",
            "What can you tell me about the attached photo? Multi-card search found no printings; do not invent cards.",
            "The attached photo was identified with multi-card search (9 printings). Quote Pokoin sold median, current asks, and liquidity for each one. Do not collapse the photo to a single card.",
        ] {
            assert_eq!(
                reply_lang(instruction, &history),
                Some(Lang::It),
                "instruction: {instruction}"
            );
            assert_eq!(reply_lang(instruction, &[]), None, "{instruction}");
        }
    }

    /// A turn whose only text is the attachment placeholder — the label a client puts in the field,
    /// or the block the server builds from the attached cards and photos — carries no language of
    /// its own, so the member's earlier words decide it.
    #[test]
    fn an_attachment_only_turn_takes_its_language_from_history() {
        let history = vec![turn(
            "user",
            "Ciao! Puoi controllare il prezzo di questa carta?",
        )];
        for placeholder in [
            "Photo attached",
            "Card attached",
            "Attached cards:\n- Ampharos ex (SV01 112)\n",
            "Attached photos (2):\n- https://pokoin.com/a.png\n- https://pokoin.com/b.png\n",
        ] {
            assert!(server_filled(placeholder), "{placeholder}");
            assert_eq!(
                reply_lang(placeholder, &history),
                Some(Lang::It),
                "placeholder: {placeholder}"
            );
            assert_eq!(
                reply_lang(placeholder, &[]),
                None,
                "placeholder: {placeholder}"
            );
        }
    }

    /// The member's words after the opening are the member's, and they decide.
    #[test]
    fn a_server_opening_with_a_question_after_it_is_a_typed_message() {
        let mixed = "Tell me about the attached card with Pokoin sold/ask/liquidity analytics \
                     first.\n\nQuanto costa in tutto, per favore? Vorrei il prezzo più basso di \
                     questa carta.";
        assert_eq!(reply_lang(mixed, &[]), Some(Lang::It));
    }

    #[test]
    fn the_history_language_is_the_members_own() {
        let history = vec![
            turn("user", "How much is the cheapest copy right now?"),
            turn(
                "assistant",
                "Ciao! Il prezzo più basso è 240 PKN su tre inserzioni.",
            ),
        ];
        assert_eq!(
            reply_lang("ok", &history),
            Some(Lang::En),
            "an answer in another language is not a request to stay in it"
        );
    }

    #[test]
    fn portuguese_and_italian_are_told_apart() {
        assert_eq!(detect("Quanto custa a carta?"), Some(Lang::Pt));
        assert_eq!(detect("Onde vejo o histórico de vendas?"), Some(Lang::Pt));
        assert_eq!(detect("Quanto costa la carta oggi?"), Some(Lang::It));
        assert_eq!(detect("¿Cuánto cuesta esta carta?"), Some(Lang::Es));
        let history = vec![turn("user", "Onde vejo o histórico de vendas?")];
        assert_eq!(reply_lang("20", &history), Some(Lang::Pt));
    }

    /// Italian, Spanish and Portuguese share their most common market words, and Danish, Swedish and
    /// Norwegian share theirs, so a message built from those words alone is scored level and claims
    /// nothing. A tie is refused by `MIN_LEAD`, which is not the interesting half: this reads the group
    /// rule on its own. `¿Mejor vender o guardar?` is Portuguese by the one point of `o`, which Spanish
    /// writes exactly the same way and does not carry — `vender` is strong in both lists and `mejor`
    /// and `guardar` are in neither — so the ordinary lead lets it through and only the group rule takes
    /// it back. That is the whole mechanism: a one-point lead between relatives is not evidence.
    #[test]
    fn a_message_scored_level_across_two_languages_claims_neither() {
        for text in [
            "Vender esta carta?",
            "¿Mejor vender o guardar?",
            "Pris?",
            "Salg?",
        ] {
            assert_eq!(detect(text), None, "detect({text}) should stay unknown");
            assert_eq!(reply_lang(text, &[]), None, "reply_lang({text})");
        }
    }

    /// A relative's vocabulary is not evidence of which language was meant, so a language of a group
    /// is pinned only on words its sisters do not carry: `quero` is Portuguese where Spanish writes
    /// `quiero`, `hva` is Norwegian where Danish writes `hvad`, `här` is Swedish where Danish and
    /// Norwegian write `her`. Without these reads the turn keeps an older language and the member is
    /// answered in it.
    #[test]
    fn a_relative_is_pinned_only_on_its_own_words() {
        assert_eq!(detect("Quero vender esta carta?"), Some(Lang::Pt));
        assert_eq!(detect("Vale a pena comprar esta carta?"), Some(Lang::Pt));
        assert_eq!(detect("¿Cuánto cuesta esta carta?"), Some(Lang::Es));
        assert_eq!(detect("Kan dere kjøpe kortet mitt?"), Some(Lang::No));
        assert_eq!(detect("Kan du kjøpe kortet mitt?"), Some(Lang::No));
        assert_eq!(
            detect("Hva koster kortet mitt på markedet nå, egentlig?"),
            Some(Lang::No)
        );
    }

    /// One word of its own is enough to claim a language: the lead breaks a tie, it does not raise
    /// the score bar. "Quanto custa a carta?" is Portuguese on `custa`, and Italian reads it only
    /// through the words Portuguese claims as well.
    #[test]
    fn a_shared_word_cannot_outvote_an_own_one() {
        assert_eq!(detect("Quanto custa a carta?"), Some(Lang::Pt));
    }

    /// A message too short to reach the score bar is still read when its few words belong to one
    /// language: a one-word follow-up is the shape these turns take, and a first turn has no history
    /// to fall back on. The language is named, not just claimed — a case like `Pris?`, which Danish and
    /// Norwegian both carry as their own word, satisfies "some language" while answering wrongly.
    #[test]
    fn a_short_message_says_its_language_on_one_word() {
        let cases = [
            ("Prezzo?", Lang::It),
            ("Che prezzo?", Lang::It),
            ("Frete?", Lang::Pt),
            ("Quanto custa?", Lang::Pt),
            ("Hva koster kortet?", Lang::No),
        ];
        for (text, lang) in cases {
            assert_eq!(
                detect(text),
                Some(lang),
                "detect({text}) should read as {lang:?}"
            );
        }
    }

    /// The shorter bar lowers the score it needs, never the lead it needs, and a card name carries no
    /// score at all: a turn that is mostly tapped cards stays unknown whatever its length.
    #[test]
    fn a_message_of_card_names_claims_no_language() {
        for text in [
            "Ampharos ex",
            "Lumineon VMAX alt art?",
            "Umbreon ex, Giratina V alt art, Mew ex",
            "Alto?",
        ] {
            assert_eq!(detect(text), None, "detect({text}) should stay unknown");
        }
    }

    /// Accented letters alone cannot carry a message to a language: they count only for a language
    /// the message also writes a word of, and the cap sits below the score a message needs. So a card
    /// name or an artist name with diacritics stays unknown, including on the discounted read the
    /// answer check uses — with the card names set aside, what is left of `"Ampharos ex öq ß"` is one
    /// umlaut and one sharp s, which is the whole case against letters standing on their own.
    #[test]
    fn letters_without_a_word_are_not_a_language() {
        assert_eq!(detect("Lumineon ßä öq"), None);
        assert_eq!(detect("Ampharos ex 12 PKN, äö"), None);
        let ignore = message_words("Ampharos ex su Cardmarket");
        assert_eq!(detect_ignoring("Ampharos ex öq ß", &ignore), None);
        assert_eq!(detect_ignoring("Ampharos ex 12 PKN, öq ß", &ignore), None);
    }

    /// The words a caller set aside are set aside entirely, accents included: the answer check discounts
    /// the card names an answer quotes, and a name's `ä` is the name's, not evidence that the answer is
    /// written in German. Letters the member wrote in a word of their own still count — the same text
    /// with nothing set aside reads German, which is the half that must not be cut.
    #[test]
    fn a_quoted_names_letters_are_not_the_answers_letters() {
        let quoted = "Käfer Möwe";
        let ignore = message_words(quoted);
        assert_eq!(
            detect_ignoring("die Käfer Möwe", &ignore),
            None,
            "one German article beside two names the member did not write"
        );
        assert_eq!(
            detect("die Käfer Möwe"),
            Some(Lang::De),
            "the member wrote those words themselves"
        );
    }

    /// The shorter bar answers to evidence, not to length in characters: four words no list knows and
    /// one the member wrote in their own language is a one-word message for this purpose. Counting the
    /// unknown words as evidence would raise the bar on a turn that said nothing in any language.
    #[test]
    fn unknown_words_do_not_raise_the_bar() {
        assert_eq!(
            detect("Zyzzarq Quuxbim Flarpex Vroomle Frete"),
            Some(Lang::Pt),
            "the message is short in the way the bar is about"
        );
        assert_eq!(detect("Zyzzarq Quuxbim Flarpex Vroomle"), None);
    }

    /// Norwegian is read as Norwegian, which is what this case used to deny: the words of the message
    /// below are Danish and Swedish for none of them. What a Norwegian message still cannot do is
    /// move the conversation on a word its sisters carry — the Danish and the Norwegian list both score
    /// `Pris?` on `pris`, so it claims nothing and the turn keeps the language the member last typed.
    #[test]
    fn norwegian_is_read_as_norwegian() {
        let question = "Hva koster kortet mitt på markedet nå?";
        assert_eq!(detect(question), Some(Lang::No));
        let history = vec![turn("user", "How much is the cheapest copy right now?")];
        assert_eq!(reply_lang(question, &history), Some(Lang::No));
        assert_eq!(reply_lang("Pris?", &history), Some(Lang::En));
        assert_eq!(reply_lang("takk", &history), Some(Lang::En));
    }
}
