# Animation & Micro-Interaction Repos Inventory (`@maxinspo`)

> **Source**: [x.com/maxinspo/status/2133856551832093171](https://x.com/maxinspo/status/2133856551832093171) (*"14 repos that make your AI agent way better at animation"*, 2026-12-18) plus the embedded 12-second showcase video from `guanmo-ai/ui-moments` (*UI Moments · 36 Interactions · 6 × 6*).
> **Stack context**: `pokoin-web` is **SolidJS 2.0 + Vite 8 + vanilla JS/CSS** with a strict zero-bloat bundle philosophy (no React, no heavy UI/animation frameworks in the main marketplace bundle). Poko video content lives in `poco-film`.

---

## Complete Inventory (All 15 Repositories)

| # | Repository | Stars | Lang | License | Last Push | What It Does | Pokoin Verdict |
|---|---|---:|---|---|---|---|---|
| 1 | [flohoeller/affectui](https://github.com/flohoeller/affectui) | 1,806 | TypeScript | MIT | 2026-12-18 | AI-agent UI component registry (React 19, single-file self-contained components with inline CSS: `ThinkingLoader`, `ToolCallCard`, `DecisionInbox`, `AgentTree`, `TraceWaterfall`, `ContextMap`, `AgentInbox`). | **Adopted now (ported to SolidJS)** — `PokoThinking.jsx` brings the 8-ray spinner, rolling blurred phase transitions, and sweeping shimmer to Poko AI chat in `ChatDock` and `Messages`. |
| 2 | [remotion-dev/skills](https://github.com/remotion-dev/skills) | 9,731 | TypeScript | — | 2026-12-14 | Official Agent Skills (`npx skills add remotion-dev/skills`) teaching coding agents best practices for programmatic video in Remotion. | **Use for Poko Shorts (`poco-film`)** — directly applicable to automated YouTube Shorts / promo renders; not a web runtime library. |
| 3 | [motiondivision/motion](https://github.com/motiondivision/motion) | 36,924 | TypeScript | MIT | 2026-12-15 | Modern animation library for JavaScript, React, and Vue (`motion.dev`). Includes hardware-accelerated WAAPI + spring physics (`motion/mini` ~2.5 KB). | **Keep on radar** — `motion/mini` is framework-agnostic and light enough if Pokoin later needs complex gesture/scroll choreography beyond CSS + WAAPI. |
| 4 | [airbnb/lottie-web](https://github.com/airbnb/lottie-web) | 33,160 | JavaScript | MIT | 2025-09-01 | Renders Adobe After Effects vector animations exported as Bodymovin JSON on Web/iOS/Android. | **Keep on radar** — only worthwhile if custom Poko mascot emotions are authored in After Effects; too heavy (~50 KB+) for standard UI controls. |
| 5 | [juliangarnier/anime](https://github.com/juliangarnier/anime) | 76,109 | JavaScript | MIT | 2026-12-16 | Versatile vanilla JS animation engine (v5) for CSS, SVG, HTML, Canvas2D, WebGL, and WebGPU, with timelines and visual editor. | **Keep on radar** — strong framework-agnostic choice if Pokoin adds a rich pack-opening or multi-element SVG celebration timeline. |
| 6 | [motion-canvas/motion-canvas](https://github.com/motion-canvas/motion-canvas) | 21,352 | TypeScript | MIT | 2026-07-02 | Generator-based TypeScript vector animation framework with real-time editor and voiceover synchronization. | **Use for Poko explainers (`poco-film`)** — strong fit for voiceover-synced videos explaining the Pokoin Pricer, CardTrader Zero, or PKN flows. |
| 7 | [ManimCommunity/manim](https://github.com/ManimCommunity/manim) | 44,447 | Python | MIT | 2026-12-17 | Community-maintained 3Blue1Brown mathematical animation engine in Python. | **Use for data/quant videos** — ideal for market-math, spread/arbitrage, or PKN tokenomics explainer clips. |
| 8 | [jonobr1/two.js](https://github.com/jonobr1/two.js) | 9,068 | JavaScript | MIT | 2026-12-16 | Renderer-agnostic 2D vector drawing API and scenegraph targeting SVG, Canvas2D, and WebGL. | **Keep on radar** — useful if Pokoin builds dense animated 2D data visuals where raw DOM SVG becomes a bottleneck. |
| 9 | [konvajs/konva](https://github.com/konvajs/konva) | 15,376 | TypeScript | MIT* | 2026-12-09 | Interactive 2D HTML5 Canvas scenegraph with per-shape events, drag/drop, transforms, caching, and image export. | **Keep on radar** — strong candidate if Pokoin adds a visual binder-page layout editor, card-lot collage builder, or grading annotation canvas. |
| 10 | [CreateJS/TweenJS](https://github.com/CreateJS/TweenJS) | 3,824 | JavaScript | MIT | 2023-12-18 | Classic chained JS tweening engine from the CreateJS/EaselJS suite. | **Superseded** — last updated in 2023; use native CSS/WAAPI, `motion/mini`, `animejs`, or tiny custom damped interpolators instead. |
| 11 | [lume/lume](https://github.com/lume/lume) | 1,856 | TypeScript | MIT | 2026-12-12 | GPU-powered 3D HTML custom elements (`<lume-scene>`, `<lume-box>`) combining CSS3D and WebGL/Three.js. | **Keep on radar** — framework-agnostic web components; exciting option for a 3D holo/foil card tilt viewer or 3D pack-rip showcase. |
| 12 | [mattdesl/gifenc](https://github.com/mattdesl/gifenc) | 644 | JavaScript | MIT | 2024-09-19 | Fast pure-JS GIF encoder (~9 KB raw, browser + Node + Web Workers, built-in PnnQuant color quantizer). | **Keep on radar** — great fit for client-side "Export animated GIF" on Flex cards, Decklists, or Portfolio highlight cards. |
| 13 | [jeremyckahn/shifty](https://github.com/jeremyckahn/shifty) | 1,869 | TypeScript | MIT | 2026-12-07 | Minimal, high-performance headless TypeScript tweening core with `Promise`/`async` support. | **Superseded for UI** — useful only as an embedded numeric tween kernel inside custom Canvas/WebGL render loops. |
| 14 | [franciscop/ola](https://github.com/franciscop/ola) | 2,178 | JavaScript | MIT | 2026-10-24 | Tiny (~1 KB gzip) real-time number interpolation / inbetweening library for smooth values, charts, and counters. | **Adopted now (zero-dep pattern)** — implemented `createSmoothNumber` (`solid/src/lib/smooth-number.js`) for fluid ScanDesk live `Batch` and `Selected` price totals. |
| 15 *(video)* | [guanmo-ai/ui-moments](https://github.com/guanmo-ai/ui-moments) | 719 | JavaScript | MIT | 2026-12-11 | Hands-on dark-mode gallery of 144 featured + 181 additional vanilla HTML/CSS/JS micro-interactions (36 shown in the tweet's video). | **Adopted now** — ported `Copy Button` morph (`CopyFeedback.jsx`), `Add to Cart` SVG check draw + emerald ring pulse (`ShopListing.jsx` + header cart badge spring pop), and spring press tokens (`--ui-spring`, `--ui-ease`). |

---

## Embedded Video Index: `guanmo-ai/ui-moments` (36 Micro-Interactions)

The post's embedded 12-second video (*"UI Moments · 36 Interactions · 6 × 6 · FOLLOW THE LIGHT"*) showcases these 36 dark-mode micro-interactions:

- **Row 1**: `01 Orbit Pair` · `02 Switch` · `03 Like` · `04 Play / Pause` · `05 Checkbox` · `06 Dash Ring`
- **Row 2**: `07 Send` · `08 Segmented` · `09 Bookmark` · `10 Search` · `11 Submit` · `12 Menu`
- **Row 3**: `13 Copy` · `14 Slider` · `15 Dark Mode` · `16 Wire Cube` · `17 Add to Cart` · `18 Follow`
- **Row 4**: `19 Pendulum` · `20 Download` · `21 Twist Lines` · `22 Favorite` · `23 Dot Ring` · `24 Mute`
- **Row 5**: `25 Stepper` · `26 Page Dots` · `27 Star Trace` · `28 Notify` · `29 Refresh` · `30 Lock`
- **Row 6**: `31 Dot Grid` · `32 Add` · `33 Constellation` · `34 Pin` · `35 Thumbs Up` · `36 Square Trace`

---

## Design Issues Solved in `pokoin-web`

1. **Poko AI waiting state (`ChatDock.jsx` & `Messages.jsx`)** — *from `flohoeller/affectui` (`ThinkingLoader`)*
   - **Before**: `Messages.jsx` rendered a bare `<p class="chat-muted">…</p>` while Poko worked; `ChatDock.jsx` showed three generic dots.
   - **After**: Shared [`PokoThinking.jsx`](../solid/src/components/PokoThinking.jsx) renders an 8-ray Pokoin-gold rotating spinner paired with smoothly rolling, blurred phase transitions (`Thinking` → `Checking cards & prices` → `Writing reply`) and a sweeping light shimmer.
2. **Flat copy confirmations (`Invite.jsx`, `Wallet.jsx`, `SellerApiPanel.jsx`, `CompetitiveDecklist.jsx`)** — *from `guanmo-ai/ui-moments` (`Copy Button`)*
   - **Before**: Plain text or static icon swap (`Copy link` → `Copied`) with abrupt width jumps.
   - **After**: Shared [`CopyFeedback.jsx`](../solid/src/components/CopyFeedback.jsx) morphs the clipboard icon into a stroke-drawn SVG checkmark while vertically slot-swapping the label with emerald confirmation feedback.
3. **Silent Add-to-Cart confirmation (`ShopListing.jsx` & `Chrome.jsx`)** — *from `guanmo-ai/ui-moments` (`Add to Cart` / `Like Burst`)*
   - **Before**: Clicking Add to Cart turned the button green statically while the topbar cart count snapped silently.
   - **After**: The listing button morphs from the cart icon into a stroke-drawn SVG checkmark with a brief emerald ring pulse, and the topbar cart count badge plays a spring pop whenever an item is added.
4. **Abrupt live batch totals (`ScanDesk.jsx`)** — *from `franciscop/ola`*
   - **Before**: Live `Batch <price>` and `Selected` totals jumped sharply as cards were scanned or repriced.
   - **After**: [`createSmoothNumber`](../solid/src/lib/smooth-number.js) smoothly interpolates the displayed total using `requestAnimationFrame` easing + `tabular-nums` (instant snap under `prefers-reduced-motion: reduce`).
5. **Tactile segmented controls (`ScanDesk.jsx`, `Profile.jsx`)** — *from `guanmo-ai/ui-moments` (`interaction.css`)*
   - **After**: Added shared `--ui-spring` and `--ui-ease` motion tokens and crisp active press/return feedback on `Table | Grid`, intent toggles, and `Local currency | PKN`.

All animations honor `@media (prefers-reduced-motion: reduce)`.
