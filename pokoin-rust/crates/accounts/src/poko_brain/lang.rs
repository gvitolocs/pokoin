//! Which language a message is written in.
//!
//! Poko answers in whatever language it feels like unless it is told, which is the reported
//! fault: an Italian question coming back in English. Detection here is a fixed word list plus
//! the letters one alphabet carries, so it costs nothing, never reaches the network, and can be
//! read and corrected in this file.
//!
//! A message that does not say (`ok`, a number, a bare card name) returns `None` rather than a
//! guess, so it cannot move the conversation's language on its own.
//!
//! Scope, named where it is bounded: the word lists below cover the languages a member is known
//! to write in. Norwegian is not one of them: its words tie the Danish and the Swedish score, so a
//! Norwegian question claims no language here and the turn keeps the one the member last typed,
//! English when none did. The rewrite that removes a sentence about the assistant's own limits
//! works in English and Italian only; see `sanitize`.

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
/// `handlers/poko_chat.rs:880-907` and `handlers/poko_bot_chat.rs:325-335` build the stand-in
/// questions, `domain/poko_chat.rs:238,252,433,448` the card, photo and directive blocks,
/// `domain/scan_chat_context.rs:409` the Scan Desk block, `domain/personal_context.rs:607` the
/// account block, and `market/src/poko-chat.js:279-281` the two placeholder labels a client can
/// put in the text field for a turn that carried only attachments. Each of those callers has to
/// keep the opening it wrote stable: a new opening here is a message this file reads as typed.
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
        strong: "quanto quanti quante prezzo prezzi carta carte realistiche vorrei potresti \
                 perche perché anche allora molto molta pochi poche poco poca miei mie mio mia \
                 sono come più meno questa questo questi queste quello quella vale costa costano \
                 vendita vendite venduto comprare vendere elenco mazzo spedizione controllare",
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
        strong: "hvad hvordan hvorfor ikke med min mine pris priser kort købe sælge sælger solgt \
                 meget kan jeg hvilken hvilke koster koste billigste dette denne",
        light: "den det de er at og på en et du til",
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
        strong: "quanto quanta quais porque como posso pode preço cartas cartões muito muita \
                 pouco meu minha esta está vender comprado vendido você não barato caro frete \
                 custa custam vejo onde histórico historico vendas venda",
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
                 mycket kan jag vilken vilka kostar kosta billigaste detta denna bästa",
        light: "och det den de ar är på en ett för du",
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
];

/// The score a message must reach to be called a language, so one shared word is not enough.
/// Three is "a sentence in this language", not "a noun it happens to share with another".
const MIN_SCORE: usize = 3;
const HELLO_SCORE: usize = 3;
const STRONG_SCORE: usize = 2;
/// A couple of accented letters in a product name is not a language either.
const LETTER_CAP: usize = 2;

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
        score += text
            .chars()
            .filter(|c| cue.letters.contains(*c))
            .count()
            .min(LETTER_CAP);
        if score > 0 {
            scored.push((cue.lang, score));
        }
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
    if top >= MIN_SCORE && top > runner_up {
        Some(lang)
    } else {
        None
    }
}

/// The words of a message, to hand to `detect_ignoring`.
pub(crate) fn message_words(text: &str) -> HashSet<String> {
    words(text).into_iter().collect()
}

/// The language this turn must answer in: the member's latest message when it says, otherwise
/// the latest turn in the conversation that did, otherwise English. Only the member's own turns
/// count: an answer the assistant gave in another language is not a request to keep going in it.
pub(crate) fn reply_lang(current: &str, history: &[Turn]) -> Lang {
    if !server_filled(current) {
        if let Some(lang) = detect(current) {
            return lang;
        }
    }
    for turn in history.iter().rev() {
        if !turn.role.trim().eq_ignore_ascii_case("user") || server_filled(&turn.text) {
            continue;
        }
        if let Some(lang) = detect(&turn.text) {
            return lang;
        }
    }
    Lang::En
}

/// The line a blocked turn is refused with, in the language the turn was pinned to. The English
/// sentence is the abuse screen's own; only its French twin is written here, so a member who wrote
/// in French is refused in French and every other language is refused with the English line.
pub(crate) fn abuse_answer(want: Lang) -> &'static str {
    match want {
        Lang::Fr => ABUSE_REPLY_FR,
        _ => super::safety::ABUSE_REPLY,
    }
}

pub(crate) const ABUSE_REPLY_FR: &str = "Je ne peux pas aider pour ça.";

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
        assert_eq!(reply_lang("ok", &history), Lang::It);
        assert_eq!(reply_lang("And the sold price?", &history), Lang::En);
        assert_eq!(reply_lang("ok", &[]), Lang::En);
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
                Lang::It,
                "instruction: {instruction}"
            );
            assert_eq!(reply_lang(instruction, &[]), Lang::En, "{instruction}");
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
                Lang::It,
                "placeholder: {placeholder}"
            );
            assert_eq!(
                reply_lang(placeholder, &[]),
                Lang::En,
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
        assert_eq!(reply_lang(mixed, &[]), Lang::It);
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
            Lang::En,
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
        assert_eq!(reply_lang("20", &history), Lang::Pt);
    }

    /// Accented letters alone cannot carry a message to a language: the cap is below the minimum
    /// score, so a card name or an artist name with diacritics stays unknown.
    #[test]
    fn letters_without_a_word_are_not_a_language() {
        assert_eq!(detect("Lumineon ßä öq"), None);
        assert_eq!(detect("Ampharos ex 12 PKN, äö"), None);
    }

    /// Norwegian has no cue list of its own. Its words tie the Danish and the Swedish score, so
    /// the message claims no language and the turn keeps the one the member last typed.
    #[test]
    fn norwegian_claims_no_language_of_its_own() {
        let question = "Hva koster kortet mitt på markedet nå?";
        assert_eq!(detect(question), None);
        let history = vec![turn("user", "How much is the cheapest copy right now?")];
        assert_eq!(reply_lang(question, &history), Lang::En);
        assert_eq!(reply_lang("takk", &history), Lang::En);
    }
}
