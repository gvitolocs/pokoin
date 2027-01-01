# Keyboard shortcuts (Scan desk)

Keyboard map for `pokoin.com/inventory/scan`. Code:
`market/src/scan-shortcuts.js`, tests `market/src/scan-shortcuts.test.js`.

## How hotkeys are scoped

Attribute hotkeys on single-card **Add card** are wrapped so they only fire
while the Quantity input has focus. Digits type the quantity; letters are not
numbers, so they are free for attributes. The helper text under that input
switches between "Use hotkeys to edit the article" and "Click this field to
edit the article". **Tab** cycles Quantity ↔ Comment inside the edit strip.
The on-screen legend buttons dispatch the same `keydown` to the focused
element, so mouse and keyboard run one code path.

After a printing is picked, Qty is focused (`data-pokoin-hotkeys="qty"`).
Letter keys edit the draft (`target: 'draft'`), digits type into Qty,
Enter/Space create, `c` creates & copies, Esc/Delete cancel. Queue row keys
still fire when no text field is focused. Ordinary inputs never receive a
shortcut.

A **focused control** owns its own keys: on a `<button>`, link, `<summary>`,
`<select>`, checkbox/radio or `[role=button|menuitem|option|checkbox|switch|tab]`
the desk releases Enter, Space and the plain letters, so the keyboard activates
the control instead of running the row key as well (P0-WEB-2). Arrows, Delete,
Backspace and every `Alt` chord stay with the desk — they have no native meaning
there. `confirm` is therefore the queue container and its rows only.

## Pokémon keys

| Shortcut | Context | Draft action | Queue action | Notes |
| --- | --- | --- | --- | --- |
| `q` | add article | condition = **NM** | condition = **NM** | Pokoin has no Mint grade; the row chip shows NM at once |
| `w` | add article | condition = **NM** | NM | — |
| `e` | add article | condition = **SP** | **SP** | Cardmarket EX ≈ Pokoin Slightly Played |
| `r` | add article | condition = **MP** | **MP** | Cardmarket GD ≈ US Moderately Played |
| `t` | add article | condition = **PL** | **PL** | Cardmarket Light Played ≈ US Played |
| `y` | add article | condition = **PL** | **PL** | — |
| `u` | add article | condition = **Poor** | **Poor** | — |
| `i` | add article | toggle `foil_state` standard ↔ **reverse** | toggle `foil_state` standard ↔ **reverse** | — |
| `o` | add article | toggle `first_edition` | toggle `first_edition` | — |
| `[` | add article | toggle `signed` | toggle `signed` | `event.code BracketLeft`, layout-safe |
| `a` | add article | language `EN` | `EN` | — |
| `s` | add article | `ES` | `ES` | — |
| `d` | add article | `DE` | `DE` | — |
| `f` | add article | `FR` | `FR` | — |
| `g` | add article | `IT` | `IT` | — |
| `h` | add article | `RU` | `RU` | — |
| `j` | add article | `JP` | `JP` | — |
| `k` | add article | `KO` | `KO` | — |
| `l` | add article | `PT` | `PT` | — |
| `m` | add article | `ZHT` | `ZHT` | — |
| `n` | add article | `NL` | `NL` | — |
| `p` | add article | `PL` | `PL` | — |
| `]` | add article | `ZH` | `ZH` | `BracketRight` |
| `z` | add article | `ID` | `ID` | — |
| `x` | add article | `TH` | `TH` | — |
| `Enter`, `Space` | add article | create the article | **confirm** the focused row (ambiguous → accepted) and move to the next row needing review | Bind to the queue and its rows; a focused control keeps the key |
| `c` | add article | create & copy: add the article, keep it selected for another identity | **duplicate** the focused row as a new article (same printing, qty 1) and focus the copy | — |
| `Delete` | add article | cancel (discard the draft) | **remove** the focused scan row (Undo restores) | — |
| `Esc` | add article | cancel | close what the desk opened (confirm, popover, stack setup, bulk popover, picker, help); with nothing open it only hands focus back to the queue; **never deletes** | A batch of hundreds must not answer Esc by losing the selection or the staged bulk edit (P0-WEB-3) |
| `v` | queue | — | previous row | — |
| `b` | queue | — | next row | — |
| digits | add article | typed into Quantity | set focused row quantity (buffer, 1–99) | — |
| `Tab` | add article | Quantity ↔ Comment | move between row cells | Browser default inside the grid |
| `Shift+Click` | inventory / listing | — | select a range of rows | Mouse |
| `Enter` | dialogs, set price / qty / comment popovers | submit | submit popover | Browser default |

Not bound because no Pokoin field exists: Pokémon **Playset** and **country
edition**. Vietnamese (`VI`) has no hotkey; menu only.

## Additional desk keys

| Shortcut | Context | Behaviour | Why this key |
| --- | --- | --- | --- |
| `↑` / `↓` | queue | previous / next row | Arrow keys; `v`/`b` also work |
| `Alt+↓` | queue | next row that needs review (ambiguous / unmatched / no price) | keeps letter keys for attributes |
| `←` / `→` | queue | previous / next **candidate printing** of the focused row | steps through printing candidates |
| `Alt+1` … `Alt+9` | queue | pick candidate N | digits are quantity |
| `.` | queue | cycle finish: standard → holo → reverse → stamped → promo → other | `i` stays reverse toggle |
| `+` / `-` | queue | quantity +1 / −1 | digits replace; +/- adjust |
| `/` | queue | open **Replace printing** search on the focused row | common "search" key |
| `Shift` + any attribute key | queue | set the **Batch Default** instead of the row (`Shift+G` = default Italian, `Shift+W` = default NM, `Shift+I` = default finish reverse, `Shift+O` default 1st ed.) | one mental map: same key, Shift = whole pile |
| `Alt+L` | scan page | focus the Batch Default **Location** field | letter `l` is Portuguese |
| `Alt+Q` | scan page | focus the Batch Default **Quantity** | |
| `Alt+P` | scan page | pause / resume accepting phone scans | |
| `Mod+Z` / `Mod+Shift+Z` | scan page | undo / redo the last queue change (delete, qty merge, edit) | platform standard |
| `Mod+Enter` | scan page | open **Add N cards to Inventory** confirmation | opens the submit dialog |
| `?` | scan page | shortcut help overlay | common convention; `Shift+/` by `event.key` |

`Mod` is ⌘ on macOS and Ctrl elsewhere. Letter shortcuts use `event.code`
when a modifier is held (macOS `Alt+L` types `¬`), `event.key` otherwise.

## TCGplayer Quicklist (concept only)

No TCGplayer artifact exists locally, so no TCGplayer key is claimed here.
Patterns taken conceptually: scan or type → the item lands in a running
list immediately; the most common attributes are one keystroke on the
active row; the list is reviewed and priced as a whole before it is
committed; nothing blocks the next scan. Pokoin's own design system and keys
above implement those patterns.

Standard Tab reachability, modal focus traps, and screen-reader standards for ScanDesk: [ACCESSIBILITY.md](ACCESSIBILITY.md).
