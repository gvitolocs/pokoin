# Pokoin landing motion

The landing page implements its scroll reveals, marquee, navbar tint, hamburger toggle, and stat count-ups in `home/landing.css` + `home/landing.js`, with no third-party motion runtime. Accent stays Pokoin gold `#FFD33D`.

---

## Motion specs

### 1. `slideInBottom`

Used on most blocks when scrolled into view.

| Property | Value |
| --- | --- |
| Initial | `opacity: 0`, `translateY(100px)` |
| End | `opacity: 1`, `translateY(0)` |
| Duration | `1000ms` |
| Easing | `outQuart` → `cubic-bezier(0.165, 0.84, 0.44, 1)` |
| Stagger | `0 / 150 / 300 / 450ms` on consecutive cards |
| Some events | `scrollOffsetValue: 20` |

**Pokoin:** `.reveal` / `.is-visible`. Sibling stagger `min(index, 3) * 150`. Hero uses explicit `data-delay`.

### 2. `growIn`

Hero mark scale-in (delay `450ms`).

| Property | Value |
| --- | --- |
| Initial | `opacity: 0`, `scale(0.75)` |
| End | `opacity: 1`, `scale(1)` |
| Duration | `1000ms` |
| Easing | `outQuart` |

**Pokoin:** `.reveal.reveal-grow` on the hero logo (`data-delay="450"`).

### 3. `Fade In On Scroll`

| Property | Value |
| --- | --- |
| Initial | `translateY(20px)`, `opacity: 0` |
| Delay | `300ms` |
| Duration | `1200ms` |
| Easing | `ease` |

**Pokoin:** `.reveal.reveal-fade` on section titles and ledes.

### 4. `gallery_marquee`

| Property | Value |
| --- | --- |
| Property | `translateX(-100%)` of `.gallery_marquee_wrap` |
| Duration | `30000ms` |
| Easing | none (linear) |
| Loop | yes (`loop: true`) |

**Pokoin:** `.marquee-track` `30s linear infinite` to `translateX(-50%)` (two copies of the strip).

### 5. `navbar_color_on_scroll`

Continuous scroll tinting.

| Scroll keyframe | Navbar background |
| --- | --- |
| `1%` | `rgba(0,0,0,0)` |
| `1.1%` | `rgba(0,0,0,0.4)` |
| Duration on the color action | `500ms` |
| CSS | `transition: background-color .2s`, `backdrop-filter: blur(5px)` |

**Pokoin:** `.nav` starts transparent; `.nav.is-scrolled` after `scrollY > 10`. Blur `5px`.

### 6. Navbar hamburger

| Line | Open |
| --- | --- |
| Top | `translateY(8px)` + `rotate(45deg)` |
| Bottom | `translateY(-8px)` + `rotate(-45deg)` |
| Middle | `opacity: 0` |
| Duration | `400ms` |
| Easing | `inOutQuint` → `cubic-bezier(0.86, 0, 0.07, 1)` |

At `≤991px`, the mobile panel slides in from the right in `400ms`.

**Pokoin:** `.nav-toggle.is-open` spans + `.nav-links` `translateX(100% → 0)` at `≤991px`.

### 7. Store buttons (CSS)

```
.store-btn { padding: .5rem 1rem; transition: all .15s }
.store-btn:hover { padding: .5rem 1.2rem }
```

**Pokoin:** `.store-btn` and `.cta-box .btn-dark`.

### 8. Nav link color

`transition: color .2s` on `.nav-links a`.

### 9. Stat count-up

`[data-count]`, **2000ms**, animated by `animateCounter` in `landing.js`.

---

## Mapping on Pokoin

| Motion | Pokoin |
| --- | --- |
| `slideInBottom` | `.reveal` |
| `growIn` | `.reveal.reveal-grow` (hero logo) |
| Fade In On Scroll | `.reveal.reveal-fade` |
| 30s marquee | `.marquee-track` 30s |
| Navbar tint | `.nav.is-scrolled` |
| Hamburger + slide-in | `.nav-toggle` + `.nav-links.is-open` |
| Store padding hover | `.store-btn:hover` |
| Counters 2s | `[data-count]` |

The hero logo stays still (no looping float animation).

**Nav bar:** transparent glass + `navbar_color_on_scroll`. The blue bloom in the bar is the hero radial (`#4452d8` at `100% 0%`) showing through. Pokoin adds a slow pulse on `.nav-glow` / `.hero-glow` so that bloom reads as live. Logo/links slide in `0.8s` outQuart.

**Footer:** logo, blurb, each column, and the bottom row use `slideInBottom` / fade (starting at opacity 0). Link color `0.2s`.

Gold section glows and gold hover on feature titles are part of the Pokoin palette.

Hover `translateY` on cards was dropped: it overwrote the 1s slide `transition`.

`prefers-reduced-motion: reduce` still skips reveals, marquee, and the extra hover lifts.

---

## App micro-interactions & repo inventory

See [ANIMATION_REPOS_INVENTORY.md](./ANIMATION_REPOS_INVENTORY.md) for the full 15-repo animation inventory and the shared SolidJS micro-interaction primitives (`PokoThinking`, `CopyFeedback`, `createSmoothNumber`, and cart/copy feedback) used across the marketplace and seller desks.
