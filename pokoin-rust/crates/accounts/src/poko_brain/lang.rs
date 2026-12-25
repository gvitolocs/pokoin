//! Which language a message is written in.
//!
//! Poko answers in whatever language it feels like unless it is told, which is the reported
//! fault: an Italian question coming back in English. Detection here is a fixed word list plus
//! the letters one alphabet carries, so it costs nothing, never reaches the network, and can be
//! read and corrected in this file.
//!
//! A message that does not say (`ok`, a number, a bare card name) returns `None` rather than a
//! guess, so it cannot move the conversation's language on its own.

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
    pub(crate) fn retry_pin(self) -> String {
        format!(
            "Rewrite the answer above entirely in {}. Keep every card name, set name, price and \
             number unchanged, and translate none of them. Do not answer in any other language.",
            self.name()
        )
    }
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
                 vender comprar vendido cual barato caro envío",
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
                 pouco meu minha esta está vender comprado vendido você não barato caro frete",
        light: "os as de do da um uma para com em que aos nas",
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
/// the latest turn in the conversation that did, otherwise English.
pub(crate) fn reply_lang(current: &str, history: &[Turn]) -> Lang {
    if let Some(lang) = detect(current) {
        return lang;
    }
    for turn in history.iter().rev() {
        if let Some(lang) = detect(&turn.text) {
            return lang;
        }
    }
    Lang::En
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
}
