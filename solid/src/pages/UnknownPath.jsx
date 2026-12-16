import { createSignal, onSettled, Show } from 'solid-js';
import { useLocation } from '@solidjs/router';
import { useGameNavigate } from '../lib/game-navigate.js';
import { gameBasename, gameHref } from '@market/game.js';
import { shortlinkCardPath } from '@market/shortlink.js';
import mascotUrl from '@market/assets/pokoin-mascot@8x.png';
import SeoHead from '../components/SeoHead.jsx';

/**
 * Any path no route matches (React UnknownPath): a numeric short link
 * (/806390, /806390/slug) opens its card. Anything else renders a Pokoin
 * Collector Card #404 experience with an inline card search bar and quick
 * marketplace navigation instead of a bare generic empty box.
 */
export default function UnknownPath() {
  const location = useLocation();
  const navigate = useGameNavigate();
  const [query, setQuery] = createSignal('');
  const [tilt, setTilt] = createSignal({ rx: 0, ry: 0, gx: 50, gy: 35, active: false });

  const path = () => location.pathname.slice(gameBasename().length) || '/';
  const shortlink = () => shortlinkCardPath(path());

  onSettled(() => {
    if (shortlink()) navigate(shortlink(), { replace: true });
  });

  function onCardMove(e) {
    const rect = e.currentTarget.getBoundingClientRect();
    if (!rect.width || !rect.height) return;
    const px = (e.clientX - rect.left) / rect.width;
    const py = (e.clientY - rect.top) / rect.height;
    setTilt({
      rx: (0.5 - py) * 14,
      ry: (px - 0.5) * 16,
      gx: Math.round(px * 100),
      gy: Math.round(py * 100),
      active: true,
    });
  }

  function onCardLeave() {
    setTilt({ rx: 0, ry: 0, gx: 50, gy: 35, active: false });
  }

  function onSearchSubmit(e) {
    e.preventDefault();
    const q = query().trim();
    if (q) {
      navigate(`/marketplace/search?q=${encodeURIComponent(q)}`);
    } else {
      navigate('/marketplace/search');
    }
  }

  function onGoBack() {
    if (typeof window !== 'undefined' && window.history.length > 1) {
      window.history.back();
    } else {
      navigate('/marketplace');
    }
  }

  const cardStyle = () => {
    const t = tilt();
    return {
      transform: `perspective(900px) rotateX(${t.rx.toFixed(2)}deg) rotateY(${t.ry.toFixed(2)}deg)`,
      '--nf-gx': `${t.gx}%`,
      '--nf-gy': `${t.gy}%`,
    };
  };

  return (
    <Show
      when={!shortlink()}
      fallback={(
        <div class="page desk" style={{ padding: '2.5rem 1.25rem', color: 'var(--muted)' }} role="status">
          Opening Pokoin…
        </div>
      )}
    >
      <div class="page desk nf-page">
        <SeoHead title="Page not found | Pokoin" description="This page is not on Pokoin." noindex />

        <section class="nf-stage" aria-labelledby="nf-heading">
          <div class="nf-card-col">
            <div
              class={['nf-card', { 'is-tilting': tilt().active }]}
              style={cardStyle()}
              onPointerMove={onCardMove}
              onPointerLeave={onCardLeave}
              aria-hidden="true"
            >
              <div class="nf-card-holo" />
              <div class="nf-card-inner">
                <div class="nf-card-head">
                  <span class="nf-card-rarity">MISSING PRINT</span>
                  <span class="nf-card-hp"><em>HP</em> 404</span>
                </div>

                <div class="nf-card-art">
                  <div class="nf-card-grid" />
                  <div class="nf-card-glow" />
                  <span class="nf-sparkle nf-sp-1" />
                  <span class="nf-sparkle nf-sp-2" />
                  <span class="nf-sparkle nf-sp-3" />
                  <img
                    class="nf-card-mascot"
                    src={mascotUrl}
                    alt=""
                    width="112"
                    height="112"
                    decoding="async"
                  />
                  <span class="nf-card-badge">?</span>
                </div>

                <div class="nf-card-body">
                  <div class="nf-card-move">
                    <span class="nf-energy" />
                    <strong>Empty Sleeve</strong>
                    <span class="nf-dmg">404</span>
                  </div>
                  <p class="nf-card-flavor">
                    Poko flipped every binder page and checked the back counter, but this route never made the set list.
                  </p>
                </div>

                <div class="nf-card-foot">
                  <span class="nf-card-set">PKN 404/404 ★</span>
                  <span class="nf-card-path" title={path()}>{path()}</span>
                </div>
              </div>
            </div>
          </div>

          <div class="nf-copy-col">
            <p class="nf-kicker">ERROR 404 · PAGE NOT FOUND</p>
            <h1 id="nf-heading" class="nf-title">This page isn’t in the binder.</h1>
            <p class="nf-lede">
              Nothing lives at <code class="nf-path-chip">{path()}</code>. It may have moved, or the link is out of date.
            </p>

            <form class="nf-search" onSubmit={onSearchSubmit} role="search" aria-label="Search Pokoin cards">
              <input
                type="search"
                class="nf-search-input"
                value={query()}
                onInput={(e) => setQuery(e.currentTarget.value)}
                placeholder="Search any card, set, or sealed product…"
                aria-label="Search cards, sets, or products"
              />
              <button type="submit" class="btn nf-search-btn">Search</button>
            </form>

            <div class="nf-actions">
              <a class="btn" href={gameHref('/marketplace')}>Browse marketplace</a>
              <a class="btn ghost" href={gameHref('/marketplace/sets')}>Explore sets</a>
              <button type="button" class="btn ghost" onClick={onGoBack}>Go back</button>
            </div>

            <nav class="nf-quick" aria-label="Popular destinations">
              <span class="nf-quick-label">Jump to</span>
              <a href={gameHref('/cardgts')}>CardGTS</a>
              <a href={gameHref('/portfolio')}>Portfolio</a>
              <a href={gameHref('/competitive')}>Competitive</a>
              <a href={gameHref('/marketplace/search')}>Advanced search</a>
            </nav>
          </div>
        </section>
      </div>
    </Show>
  );
}
