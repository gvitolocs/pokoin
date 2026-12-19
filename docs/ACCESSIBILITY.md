# Accessibility Standards (Keyboard & Screen Reader)

Baseline accessibility contract for the SolidJS marketplace (`solid/`) and landing page (`index.html`), established after the 2026-12-19 check-up and shipped in PR #979 (`13979a1b5e61`).

## Shared Primitives (`solid/src/lib/a11y.js`)

Unit tests: `solid/src/lib/a11y.test.js`.

| Helper | Contract | Used in |
| --- | --- | --- |
| `useDialogFocusTrap(open, getContainer, onEscape)` | Captures trigger element, moves initial focus inside (`[autofocus]` or first focusable), wraps `Tab`/`Shift+Tab`, closes on `Escape`, restores focus to trigger on close. | `ShipFromCountryGate`, `ScanDesk` modals (`Remove all`, `Add to inventory`, `Change batch defaults?`), `HelpOverlay` (`bars.jsx`). (`QuickSellDialog` and `OfferBar` maintain matching traps.) |
| `focusSelectedOption(listEl)` | Moves focus to `[role="option"][aria-selected="true"]` (or first enabled option) when a custom listbox opens. | `ScanIconMenu`, `ConditionPick`, `ListingLangPick`, `LangToggle`, `PrintLangToggle`. |
| `handleListboxKeyDown(event, listEl, { onClose, triggerEl })` | `ArrowDown`/`ArrowUp`/`Home`/`End` navigation across `[role="option"]` buttons, `Escape` closes and returns focus to `triggerEl`, `Tab` closes cleanly. | `ScanIconMenu`, `ConditionPick`, `ListingLangPick`, `GameSelect`, `LangToggle`, `PrintLangToggle`. |
| `focusableInside(container)` | Returns visible, enabled focusable elements inside a container. | `useDialogFocusTrap`. |

## Surface Guarantees

### 1. Shell, Landmarks & Global Header (`Chrome.jsx`, `SearchBox.jsx`, `SearchToggles.jsx`, `CartDrop.jsx`)
- **Skip link:** `<a class="skip-link" href="#main-content">Skip to main content</a>` is Tab stop 1 on every SolidJS page (styled in `market/src/styles.css`, matching `index.html`), jumping to `<main id="main-content" tabindex="-1">`.
- **No hover-card keyboard traps:** `NavHover` opens previews on pointer hover only (never `onFocusIn`) so keyboard users do not get forced through the 54-TCG `MarketPreview` grid on every page load. Pressing `Escape` dismisses any open header popover.
- **No ghost Tab stops:** Desktop `SearchBox` keeps its visually hidden `<button class="sr-only" type="submit">` out of Tab order (`tabindex={-1}`); `Enter` in the combobox submits the form.
- **Valid ARIA listboxes:** `GameSelect`, `LangToggle`, and `PrintLangToggle` put `role="presentation"` on `<li>` and `role="option"` + `aria-selected` directly on `<button>`. Opening `GameSelect` focuses the filter `<input>`; `ArrowDown` moves into matching game options and `Escape` returns focus to the trigger.
- **Cart tray links:** Card thumbnail links in `CartDrop.jsx` carry `aria-label={row().name || 'View card'}`.

### 2. Card Detail Desk (`Card.jsx`, `SoldPriceGraph.jsx`)
- **Price History Chart:** `.sold-graph-plot` (`tabindex="0"`, `role="group"`, `aria-roledescription="price chart"`) exposes a computed price-range summary in `aria-label` and supports `ArrowLeft`/`ArrowRight`/`Home`/`End`/`Enter`/`Escape` date scrubbing into the live `role="status"` tooltip.
- **Watchlist & OOS:** Watchlist button exposes `aria-label="Watchlist"` and `aria-pressed`; out-of-stock `—` provides an `sr-only` explanation alongside `aria-hidden="true"` on the dash.
- **Artwork zoom modal:** Native `<dialog class="zoom">` carries `aria-label` (`<Card> full-size artwork`) and a focusable `button.zoom-close` (`aria-label="Close artwork preview"`).

### 3. Seller Onboarding (`/scan`, `ScanDesk.jsx`, `ListingForm.jsx`, `ShipFromCountryGate.jsx`, `Desk.jsx`)
- **Web Scanner (`/scan`):** `section.scan-results` carries `aria-live="polite" aria-atomic="true"` to announce recognition outcomes; the hidden `.scan-file` `<input type="file">` uses `tabindex="-1" aria-hidden="true"`; `.scan-match-art` uses `tabindex="-1" aria-hidden="true"` to avoid duplicate consecutive links before `Open card`.
- **Scan Desk (`/dashboard/scan`):** `"Select every row"` and all 16 per-row editing/action controls in `rows.jsx` are reachable via standard `Tab` alongside power-user shortcuts ([KEYBOARD_SHORTCUTS.md](KEYBOARD_SHORTCUTS.md)). Portaled `ScanIconMenu` dropdowns (`pickers.jsx`) manage focus on open, support arrow/Escape keys, and restore trigger focus.
- **Inline Listing & Alerts:** `ListingForm.jsx` error and confirmation lines announce unconditionally via `role="alert"` and `role="status" aria-live="polite"`; `Desk.jsx` `Alert` and `ShipFromCountryGate.jsx` errors use `role="alert"`.

## Open P2/P3 Follow-ups
1. Populate a non-empty `<h1>` on `/marketplace` when `PromoCarousel` displays a logo-only slide.
2. Add arrow-key roving `tabindex` (or switch to `role="group"` + `aria-pressed`) and full language names on `Card.jsx` condition/language chips.
3. Add a keyboard disclosure control for the header Cart preview tray (`Chrome.jsx`).
4. Audit remaining `outline: none` rules in `market/src/styles.css`, `search-box.css`, and `scan-desk.css` to guarantee a consistent high-contrast `:focus-visible` ring on dark backgrounds.
