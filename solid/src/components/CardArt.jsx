import { createEffect, createMemo, createSignal, onCleanup, onSettled, Show } from 'solid-js';
import { artRectFor, artTileStyles } from '@market/art-cut.js';
import { artworkCleanFullArtSrc, artworkFigureCutoutSrc, artworkFigureMaskSrc, figureOrigin, loadFigureBox } from '@market/art-figure-mask.js';
import { cardReference, writeListingDrag } from '@market/chat-listing.js';
import { DEAD_IMAGE, rememberImageFallback, workingImage } from '@market/image-fallback-memo.js';
import { cdnFetchUrl, rasterSiblings } from '@market/image-urls.js';
import { heroOpen, onHeroGate } from '@market/hero-gate.js';
import { isCardTraderPlaceholderSize, MISSING_CARD_RETRY_MS, MISSING_CARD_SRC, retryImageUrl } from '@market/missing-card.js';
import { langScanLanguage, langScanUrl } from '@market/lang-scans.js';
import { searchLang } from '../stores/locale.js';

function artDebugEnabled() {
  try {
    return typeof localStorage !== 'undefined' && localStorage.getItem('pokoinDebugArt') === '1';
  } catch {
    return false;
  }
}

function logCardArt(event, detail) {
  if (typeof console === 'undefined' || typeof console.warn !== 'function') return;
  if (event !== 'error' && event !== 'retry' && event !== 'dead' && event !== 'placeholder' && !artDebugEnabled()) return;
  console.warn('[pokoin:card-art]', event, detail);
}

/**
 * Card scan with CDN sibling fallback:
 * each failed URL, or a CardTrader grey placeholder size, steps to the next
 * raster sibling; when the last one fails the list is fetched once more
 * (`r=1`, after MISSING_CARD_RETRY_MS), then the Pokoin missing-card scan.
 * Only the <img> src changes on a fallback — nothing else re-renders.
 *
 * `langScans` (a card row's `langScans`) puts the TCGdex scan in the picked
 * card language first (market/src/lang-scans.js); the leftover scan is its
 * fallback. Crops (`cut`) keep the leftover: their windows are measured on it.
 *
 * `cutSurface` names the tile shape (`album`, `artist-thumb`, `shop`, `suggest`) and
 * both only choose the rectangle and fit that `@market/art-cut.js` derives from the
 * card.
 */
/** Clean text-free full-art URLs confirmed present or 404 so hover crossfades stay instant. */
const loadedCleanFullArt = new Set();
const missingCleanFullArt = new Set();
const loadingCleanFullArt = new Map();

function preloadCleanFullArt(url) {
  if (!url || typeof Image !== 'function') return Promise.resolve(false);
  if (loadedCleanFullArt.has(url)) return Promise.resolve(true);
  if (missingCleanFullArt.has(url)) return Promise.resolve(false);
  const inflight = loadingCleanFullArt.get(url);
  if (inflight) return inflight;
  const p = new Promise((resolve) => {
    const pre = new Image();
    pre.decoding = 'async';
    pre.onload = () => {
      loadingCleanFullArt.delete(url);
      loadedCleanFullArt.add(url);
      resolve(true);
    };
    pre.onerror = () => {
      loadingCleanFullArt.delete(url);
      missingCleanFullArt.add(url);
      resolve(false);
    };
    pre.src = url;
  });
  loadingCleanFullArt.set(url, p);
  return p;
}

export default function CardArt(props) {
  const langSrc = () => (props.cut ? '' : langScanUrl(props.langScans, searchLang()));
  const urls = createMemo(
    () => [langSrc(), ...rasterSiblings(props.src, { full: Boolean(props.full) }).map(cdnFetchUrl)].filter(Boolean),
    { equals: (a, b) => a.length === b.length && a.every((u, i) => u === b[i]) },
  );
  // Writable derived state: both reset whenever the sibling list changes.
  // A sibling that loaded here before is tried first, so a revisit never
  // repaints through the failing ones (.jpg → .png → .webp).
  const firstIndex = (list) => Math.max(0, list.indexOf(workingImage(list[0])));

  const [index, setIndex] = createSignal(() => firstIndex(urls()));
  // All siblings failed here before, retry round included: the missing-card scan at once.
  const [dead, setDead] = createSignal(() => workingImage(urls()[0]) === DEAD_IMAGE);
  // 0 on the first pass, 1 on the retry round. Memo keys stay un-busted.
  const [retry, setRetry] = createSignal(() => (urls(), 0));
  const current = () => urls()[index()] || '';
  const shown = () => retryImageUrl(current(), retry());
  const cardId = () => props.card?.id || props.card?.card_id || '';
  let errorSent = false;
  const [imgEl, setImgEl] = createSignal(null);
  let retryTimer = 0;
  const clearRetry = () => {
    clearTimeout(retryTimer);
    retryTimer = 0;
  };
  onCleanup(clearRetry);
  // Thumbnails wait while a desk hero loads (market/src/hero-gate.js); full
  // scans never do.
  const [gateOpen, setGateOpen] = createSignal(heroOpen());
  onSettled(() => {
    const stop = onHeroGate(setGateOpen);
    setGateOpen(heroOpen());
    return stop;
  });

  function failCurrent({ retryable = true } = {}) {
    const list = urls();
    const at = index();
    const next = at + 1;
    if (next < list.length) {
      logCardArt('error', { full: props.full, cardId: cardId(), failed: list[at], next: list[next], siblings: list });
      setIndex(next);
      return;
    }
    // One dropped request or a slow origin is not a missing scan: walk the
    // list once more before the missing-card scan is shown and remembered.
    if (retryable && !retry()) {
      if (retryTimer) return;
      logCardArt('retry', { full: props.full, cardId: cardId(), failed: list[at], inMs: MISSING_CARD_RETRY_MS });
      retryTimer = setTimeout(() => {
        retryTimer = 0;
        if (urls() !== list) return;
        setIndex(0);
        setRetry(1);
      }, MISSING_CARD_RETRY_MS);
      return;
    }
    clearRetry();
    setDead(true);
    rememberImageFallback(list[0], DEAD_IMAGE, { keepMs: 6 * 60 * 60_000 });
    logCardArt('dead', { full: props.full, cardId: cardId(), src: props.src, siblings: list });
    if (!errorSent) {
      errorSent = true;
      props.onError?.();
    }
  }

  function acceptIfScan(node) {
    if (!node || !node.complete || node.naturalWidth <= 0) return;
    if (isCardTraderPlaceholderSize(node.naturalWidth, node.naturalHeight)) {
      logCardArt('placeholder', { full: props.full, cardId: cardId(), src: node.currentSrc, natural: `${node.naturalWidth}x${node.naturalHeight}` });
      // A real placeholder file: fetching it again would not help.
      failCurrent({ retryable: false });
      return;
    }
    if (index() > 0) rememberImageFallback(urls()[0], current());
    if (props.full) {
      logCardArt('load', { cardId: cardId(), src: node.currentSrc, natural: `${node.naturalWidth}x${node.naturalHeight}` });
    }
    props.onLoad?.(node);
  }

  // A new sibling list starts its own first pass.
  createEffect(urls, () => {
    clearRetry();
    errorSent = false;
  });

  createEffect(() => ({ length: urls().length, isDead: dead() }), ({ length, isDead }) => {
    if ((length && !isDead) || errorSent) return;
    errorSent = true;
    logCardArt('dead', { full: props.full, cardId: cardId(), src: props.src, reason: length ? 'memo-dead' : 'empty-siblings' });
    props.onError?.();
  });

  // A memo, not a getter: onSettled below may not create primitives, and
  // reading a compiled prop getter there would.
  const figureMask = createMemo(() => props.figureMask
    ?? (props.cut && props.cutSurface === 'album' ? artworkFigureMaskSrc(props.card) : ''));
  const cleanFullArt = createMemo(() => (props.cut && props.cutSurface === 'album' ? artworkCleanFullArtSrc(props.card) : ''));
  const figureCutout = createMemo(() => (props.cut && props.cutSurface === 'album' ? artworkFigureCutoutSrc(props.card) : ''));
  // One geometry for the tile crop and for the hover layer's origin, so the
  // lifted painting always sits where the cut placed it.
  const cutGeometry = createMemo(() => artRectFor(props.card, { surface: props.cutSurface }));
  const cutStyle = createMemo(() => {
    const cut = cutGeometry();
    return artTileStyles(cut.rect, { cellAspect: cut.cellAspect, fit: cut.fit });
  });
  const [showFigure, setShowFigure] = createSignal(false);
  const [figurePhase, setFigurePhase] = createSignal('in');
  const [figureHit, setFigureHit] = createSignal(null);
  const [cleanArtLoadedUrl, setCleanArtLoadedUrl] = createSignal('');
  const [figureCutoutLoadedUrl, setFigureCutoutLoadedUrl] = createSignal('');
  const activeCleanArt = createMemo(() => {
    const raw = cleanFullArt();
    if (!raw) return '';
    const url = cdnFetchUrl(raw);
    if (loadedCleanFullArt.has(url) || cleanArtLoadedUrl() === url) return url;
    return '';
  });
  const activeFigureCutout = createMemo(() => {
    const raw = figureCutout();
    if (!raw) return '';
    const url = cdnFetchUrl(raw);
    if (loadedCleanFullArt.has(url) || figureCutoutLoadedUrl() === url) return url;
    return '';
  });
  const figureOriginStyle = createMemo(() => {
    const mask = figureMask();
    const hit = figureHit();
    if (!hit || hit.mask !== mask || !hit.box) return {};
    const origin = figureOrigin(hit.box, cutGeometry().rect);
    return {
      '--figure-cx': String(origin.x),
      '--figure-cy': String(origin.y),
    };
  });
  const figureHoverStyle = createMemo(() => ({
    '--art-figure-mask': activeFigureCutout() ? 'none' : `url("${cdnFetchUrl(figureMask())}")`,
    ...figureOriginStyle(),
  }));
  // Solid 2.0 requires the two-argument createEffect(compute, effect) form; a
  // single-argument call crashes at runtime reading `.effect` off undefined.
  // Tracking both figureMask() and the mounted element ensures tiles whose
  // `card.version` or <img> hydrates after first paint still bind hover cleanly.
  createEffect(
    () => [figureMask(), imgEl()?.closest('.tile') || null],
    ([mask, node]) => {
      if (!node || !mask) return undefined;
    // CSS exit is 220ms. The margin lets the scale and 3D tilt land on the
    // painting before the layers unmount.
    const exitMs = 240;
    let exitTimer = 0;
    let exitGen = 0;
    let tiltRaf = 0;
    let pendingEvent = null;
    const reducedMotion = () => {
      try {
        return window.matchMedia('(prefers-reduced-motion: reduce)').matches;
      } catch {
        return false;
      }
    };
    const clearTilt = () => {
      if (tiltRaf) {
        window.cancelAnimationFrame(tiltRaf);
        tiltRaf = 0;
      }
      pendingEvent = null;
      node.style.removeProperty('--fig-rx');
      node.style.removeProperty('--fig-ry');
      node.style.removeProperty('--fig-px');
      node.style.removeProperty('--fig-py');
    };
    const applyTilt = (event) => {
      if (!event || reducedMotion()) return;
      const rect = node.getBoundingClientRect();
      if (!rect.width || !rect.height) return;
      const nx = Math.max(-1, Math.min(1, ((event.clientX - rect.left) / rect.width) * 2 - 1));
      const ny = Math.max(-1, Math.min(1, ((event.clientY - rect.top) / rect.height) * 2 - 1));
      node.style.setProperty('--fig-rx', `${(-ny * 8.5).toFixed(2)}deg`);
      node.style.setProperty('--fig-ry', `${(nx * 10.5).toFixed(2)}deg`);
      node.style.setProperty('--fig-px', `${(nx * 12).toFixed(1)}px`);
      node.style.setProperty('--fig-py', `${(ny * 8).toFixed(1)}px`);
    };
    const onMove = (event) => {
      if (reducedMotion()) return;
      pendingEvent = event;
      if (tiltRaf) return;
      tiltRaf = window.requestAnimationFrame(() => {
        tiltRaf = 0;
        if (pendingEvent) applyTilt(pendingEvent);
        pendingEvent = null;
      });
    };
    const enter = (event) => {
      const mask = figureMask();
      if (!mask) return;
      exitGen += 1;
      const gen = exitGen;
      const cleanRaw = cleanFullArt();
      if (cleanRaw) {
        const cleanUrl = cdnFetchUrl(cleanRaw);
        if (loadedCleanFullArt.has(cleanUrl)) {
          setCleanArtLoadedUrl(cleanUrl);
        } else if (!missingCleanFullArt.has(cleanUrl)) {
          preloadCleanFullArt(cleanUrl).then((ok) => {
            if (ok && cleanFullArt() === cleanRaw) setCleanArtLoadedUrl(cleanUrl);
          });
        }
      }
      const cutoutRaw = figureCutout();
      const boxUrl = cdnFetchUrl(cutoutRaw || mask);
      const maskUrl = cutoutRaw ? cdnFetchUrl(mask) : boxUrl;
      window.clearTimeout(exitTimer);
      exitTimer = 0;
      const hit = figureHit();
      if (hit && hit.mask === mask && (!cutoutRaw || loadedCleanFullArt.has(boxUrl) || figureCutoutLoadedUrl() === boxUrl)) {
        setFigurePhase('in');
        setShowFigure(true);
        if (event && 'clientX' in event) applyTilt(event);
        return;
      }
      const reveal = (box, fromCutout) => {
        if (figureMask() !== mask || gen !== exitGen) return;
        if (fromCutout && figureCutout() === cutoutRaw) {
          loadedCleanFullArt.add(boxUrl);
          setFigureCutoutLoadedUrl(boxUrl);
        }
        setFigureHit({ mask, box });
        setFigurePhase('in');
        setShowFigure(true);
        if (event && 'clientX' in event) applyTilt(event);
      };
      const hide = () => {
        if (figureMask() !== mask || gen !== exitGen) return;
        clearTilt();
        setShowFigure(false);
      };
      loadFigureBox(boxUrl).then((box) => {
        if (box) return reveal(box, Boolean(cutoutRaw));
        if (!cutoutRaw) {
          // A null box is not a missing mask: readFigureBox returns null on transient
          // network and decode blips too, and loadFigureBox already drops failed
          // promises so the next hover measures the mask again from scratch.
          return hide();
        }
        // A blipped cutout request is not a missing cutout: measure the shared
        // alpha mask instead, and never poison this card's hover for the session.
        return loadFigureBox(maskUrl).then((maskBox) => {
          if (!maskBox) return hide();
          return reveal(maskBox, false);
        });
      });
    };
    const leave = () => {
      exitGen += 1;
      window.clearTimeout(exitTimer);
      exitTimer = 0;
      clearTilt();
      if (reducedMotion()) {
        setShowFigure(false);
        return;
      }
      const gen = exitGen;
      setFigurePhase('out');
      exitTimer = window.setTimeout(() => {
        exitTimer = 0;
        if (gen !== exitGen) return;
        setShowFigure(false);
      }, exitMs);
    };
    const onFocusOut = (event) => {
      const next = event.relatedTarget;
      if (next && node.contains(next)) return;
      leave();
    };
    node.addEventListener('pointerenter', enter);
    node.addEventListener('pointermove', onMove, { passive: true });
    node.addEventListener('pointerleave', leave);
    node.addEventListener('focusin', enter);
    node.addEventListener('focusout', onFocusOut);
    return () => {
      exitGen += 1;
      window.clearTimeout(exitTimer);
      clearTilt();
      node.removeEventListener('pointerenter', enter);
      node.removeEventListener('pointermove', onMove);
      node.removeEventListener('pointerleave', leave);
      node.removeEventListener('focusin', enter);
      node.removeEventListener('focusout', onFocusOut);
    };
  });

  const morphAttr = () => {
    const key = props.morphKey;
    return key == null || key === '' ? undefined : String(key);
  };

  const placeholder = () => (
    <img
      class={['missing-card', props.class]}
      src={MISSING_CARD_SRC}
      alt={props.alt || ''}
      width="630"
      height="880"
      draggable="false"
      data-morph={morphAttr()}
      onClick={(event) => props.onClick?.(event)}
    />
  );

  const image = () => (
    <Show when={props.full || gateOpen()} fallback={<span ref={setImgEl} class="tile-ph" aria-hidden="true" data-morph={morphAttr()} />}>
      <img
        ref={setImgEl}
        class={[props.class, { 'is-lang-scan': Boolean(langScanLanguage(current())) }]}
        alt={props.alt || ''}
        loading={props.loading}
        fetchpriority={props.fetchPriority}
        decoding={props.full ? 'sync' : 'async'}
        data-morph={morphAttr()}
        // src last, like React DOM does for <img>: loading / decoding /
        // fetchpriority must be on the element before the URL is.
        src={shown()}
        // Enumerated attribute, not boolean: "false" stops the native image ghost.
        draggable={props.dragCard ? 'true' : 'false'}
        onClick={(event) => props.onClick?.(event)}
        onLoad={(event) => acceptIfScan(event.currentTarget)}
        onError={() => failCurrent()}
        onDragStart={(event) => {
          const card = props.dragCard;
          if (!card) return;
          writeListingDrag(event, card.kind && card.cardName ? card : cardReference(card));
        }}
      />
    </Show>
  );

  return (
    <Show
      when={current() && !dead()}
      fallback={(
        <Show when={props.fallback !== 'hide'}>
          <Show when={props.cut} fallback={placeholder()}>
            <span class="art-cut" style={cutStyle()} data-morph={morphAttr()}>{placeholder()}</span>
          </Show>
        </Show>
      )}
    >
      <Show when={props.cut} fallback={image()}>
        <span class="art-cut" style={cutStyle()} data-morph={morphAttr()}>
          {image()}
          <Show when={activeCleanArt() && showFigure()}>
            <img
              class="art-clean-base"
              data-figure={figurePhase()}
              src={activeCleanArt()}
              alt=""
              aria-hidden="true"
              draggable="false"
              decoding="async"
            />
          </Show>
          <Show when={figureMask() && showFigure()}>
            <img
              class="art-figure-layer art-figure-shadow"
              data-figure={figurePhase()}
              src={activeFigureCutout() || cdnFetchUrl(figureMask())}
              alt=""
              aria-hidden="true"
              draggable="false"
              loading="lazy"
              decoding="async"
              style={figureOriginStyle()}
            />
            <img
              class="art-figure-layer art-figure-hover"
              data-figure={figurePhase()}
              src={activeFigureCutout() || shown()}
              alt=""
              aria-hidden="true"
              draggable="false"
              loading="lazy"
              decoding="async"
              style={figureHoverStyle()}
            />
          </Show>
        </span>
      </Show>
    </Show>
  );
}
