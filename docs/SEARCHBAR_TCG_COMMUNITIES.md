# Multi-TCG Community Searchbar Architecture

Pokoin supports **54 trading card games** (`market/src/game.js`). Every TCG community searches differently — One Piece collectors type `OP05-119`, `op5 119`, `Manga`, `AA`, or `G5`; Magic players type 3-letter set codes (`MH3`, `LTR`, `CMM`) and staples (`Bob`, `Gary`, `Goyf`, `Sad Robot`); Yu-Gi-Oh! duelists type `QCR`, `Starlight`, `BEWD`, `Ash`, `Imperm`; Lorcana collectors type `TFC`, `Ench`, `AWNW`; Riftbound players type `OGN-303`, `Overnumbered`, `Ahri ON`; Flesh and Blood players type `CNC`, `Tunic CF`, `WTR001`; Union Arena players type franchise acronyms (`JJK`, `HxH`, `KNY`, `MHA`).

## Implementation

| File | Role |
| --- | --- |
| `market/src/tcg-search-enhance.js` | Pure, framework-free registry covering all 54 TCGs: per-game placeholders, curated popular community chips, syntax tips, game-scoped community nickname/set/rarity aliases, card-code normalizers, per-game recent search storage (`pokoin.search.recent.v1`), and `/` shortcut guard. |
| `market/src/tcg-search-enhance.test.js` | Automated unit test verifying 100% coverage of all 54 games in `GAMES`, cross-game isolation, prefix-typing safety, card-code normalization, recent search persistence, and `/` shortcut rules. |
| `market/src/suggest-rank.js` | Extended Pokémon `ART_ALIAS_COMPACT` and `ART_PRINTING_RE` with `aa`, `altart`, `tg`, `gg`, `trainergallery`, `galariangallery`. |
| `solid/src/components/SearchBox.jsx` | Dynamic per-TCG placeholder, global `/` focus shortcut, two-step `Escape` & accessible Clear (`×`) button, empty-focus discovery panel (per-game Recent + Popular chips + syntax tip), community query expansion with `"Community match: …"` hint pill, and faster 80 ms non-Pokémon suggest debounce. |
| `solid/src/landing/LandingSearch.jsx` | Uses `tcgSearchPlaceholder` on desktop hero searchbars. |
| `solid/src/pages/Search.jsx` | Applies `expandCommunityQuery` to full search results pages with a `"Matched …"` status banner and a one-click `"Search literally for …"` (`?raw=1`) escape hatch. |
| `market/src/search-box.css` | Styles `.search-clear`, `.suggest-discover`, `.suggest-chips`, `.suggest-tip`, `.suggest-alias-hint`, and `.search-alias-banner` (responsive across desktop, mobile, and `<= 380px` foldable cover screens). |

## Safety & Collision Guarantees

1. **Zero cross-game bleed**: Every alias dictionary is strictly keyed by `game().id`. `SP` in Weiss Schwarz / One Piece never touches Pokémon; `CNC` only expands in Flesh and Blood; `BEWD` only expands in Yu-Gi-Oh!; `Bob` only expands in Magic.
2. **No mid-word prefix hijacking**: Short 2-character abbreviations (`aa`, `ea`, `bl`, `cf`, `rf`, `sc`, `hs`, `dm`, `g5`, `on`, `ap`, `td`, `fa`, `sl`) live in `pairedTerms` and ONLY expand when the query has `>= 2` tokens (e.g. `luffy aa`, `vader sc`, `elsa cf`), never as a lone 2-letter prefix.
3. **Transparent & reversible**: The user's typed text in `<input>` is never overwritten. Live suggestions show a subtle `Community match: …` banner, and the full results page offers a one-click `Search literally` (`raw=1`) toggle.
4. **Accessible & foldable-safe**: Clear (`×`) uses `aria-label="Clear search"`, `/` ignores inputs/textareas/selects/contentEditable/dialogs, discovery chips meet touch-target guidelines on mobile, and `<= 380px` cover screens keep zero horizontal overflow.
