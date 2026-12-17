import { createSignal, Show } from 'solid-js';
import { releaseHero } from '@market/hero-gate.js';
import { isLandscapePrintName } from '@market/art-cut-landscape.js';
import { getChatDock } from '@market/chat-dock-store.js';
import { referenceForPeer, writeListingDrag } from '@market/chat-listing.js';
import { langScanLabel } from '@market/lang-scans.js';
import { cardImageAlt } from '@market/seo.js';
import { isSingleKind } from '@market/identity.js';
import { cardSelected, deskDragReference, dragPayload } from '../../lib/select-band.js';
import CardArt from '../CardArt.jsx';

/** Drag payload for the desk scan: the open chat peer's listing when there is one. */
export function dragThisCard(card, offers) {
  const dock = getChatDock();
  const username = dock.peerLabel && dock.peerLabel !== 'Seller' ? dock.peerLabel : '';
  return referenceForPeer(card, offers, { uid: dock.peer, username });
}

export function isLandscapeDesk(card) {
  return isLandscapePrintName(card?.name)
    || String(card?.artLayout || card?.art_layout || '').toLowerCase() === 'landscape';
}

export function Chevron(props) {
  return (
    <svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true">
      <path
        fill="currentColor"
        d={props.dir === 'left'
          ? 'M15.41 7.41 14 6l-6 6 6 6 1.41-1.41L10.83 12z'
          : 'M8.59 16.59 13.17 12 8.59 7.41 10 6l6 6-6 6z'}
      />
    </svg>
  );
}

/**
 * The large desk scan: click or
 * Enter/Space zooms. It joins the page multi-select (data-card-id), so a drag
 * carries the mixed desk pile or the selected cards when it is part of one,
 * else the card (or the open chat's listing).
 */
export default function DeskArtFrame(props) {
  const id = () => String(props.card?.id || '');
  const picked = () => Boolean(id() && cardSelected().has(id()));
  // "Italian scan" under a painted language scan; cleared when the leftover
  // JPEG paints instead (no scan in that language, or it failed).
  const [langLabel, setLangLabel] = createSignal('');
  function dragStart(event) {
    const mixed = deskDragReference({ heldCard: props.card });
    if (mixed) {
      writeListingDrag(event, mixed);
      return;
    }
    const group = dragPayload(props.card);
    writeListingDrag(event, group?.kind === 'cards' ? group : dragThisCard(props.card, props.offers || []));
  }
  return (
    <div
      role="button"
      tabindex="0"
      class={['art-frame', { 'is-selected': picked(), 'is-landscape': isLandscapeDesk(props.card), 'is-product': Boolean(props.card && !isSingleKind(props.card)) }]}
      data-card-id={id() || undefined}
      draggable="true"
      onClick={() => props.onZoom?.()}
      onKeyDown={(event) => {
        if (event.key !== 'Enter' && event.key !== ' ') return;
        event.preventDefault();
        props.onZoom?.();
      }}
      onDragStart={dragStart}
    >
      <Show when={props.art} fallback={<span class="tile-ph" />}>
        <CardArt
          src={props.art}
          card={props.card}
          // A variant scan (props.note: the reverse holo) is the scan itself, never a language swap.
          langScans={props.note || isLandscapeDesk(props.card) ? undefined : props.card?.langScans}
          alt={cardImageAlt(props.card)}
          fetchPriority="high"
          full
          // Open the gate as soon as the hero scan paints or exhausts its retries,
          // so missing scans never freeze thumbnails on this desk or the next page.
          onLoad={(node) => {
            setLangLabel(langScanLabel(node?.currentSrc || node?.src));
            releaseHero();
          }}
          onError={() => {
            setLangLabel('');
            releaseHero();
            console.warn('[pokoin:desk-art] hero failed', {
              cardId: props.card?.id,
              art: props.art,
              imageUrl: props.card?.imageUrl,
              heroImageUrl: props.card?.heroImageUrl,
            });
          }}
        />
      </Show>
      <Show when={props.note || langLabel()}>
        <span class="lang-scan-note">{props.note || langLabel()}</span>
      </Show>
    </div>
  );
}
