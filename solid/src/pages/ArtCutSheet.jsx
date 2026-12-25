import { For, Show, createEffect, createMemo, createSignal } from 'solid-js';
import { useSearchParams } from '@solidjs/router';
import {
  artFamilyTables,
  artRectFor,
  isFeatureAlbumArt,
  isItemAlbumCard,
  isLandscapePrintName,
} from '@market/art-cut.js';
import { fetchArtist, fetchExpansion, imageSrc } from '@market/api.js';
import { displayName, printingIdentity } from '@market/identity.js';
import CardTile from '../components/CardTile.jsx';
import TestDock from '../components/TestDock.jsx';
import { BoardBar, usePageTitle } from './tools/board.jsx';

const REVISION = '2026-12-25';
const CARD_LIMIT = 240;
const ROW_LIMIT = 90;

/**
 * Review board only, on the same terms as the other preview surfaces
 * (SellerHome's `dashPreview`, the chat's `pokoPreview`): a Vite dev build, or a
 * loopback host. A production origin never serves it.
 */
function cutsBoardOpen() {
  if (import.meta.env.DEV) return true;
  if (typeof window === 'undefined') return false;
  const host = window.location.hostname;
  return host === 'localhost' || host === '127.0.0.1';
}

const TABLES = artFamilyTables();

const WINDOW_FAMILIES = Object.entries(TABLES.window).map(([id, row]) => ({ id, ...row }));
const FULL_ART_FAMILIES = Object.entries(TABLES.fullArt).map(([id, row]) => ({ id, ...row }));

function statusTone(status) {
  if (status === 'provisional') return 'is-provisional';
  if (status === 'fallback') return 'is-fallback';
  if (status === 'card') return 'is-card';
  return 'is-measured';
}

/** One row of the sheet: the annotated scan, the album tile, and where its numbers came from. */
function CutRow(props) {
  const card = () => props.card;
  const geometry = createMemo(() => artRectFor(card(), { surface: 'album' }));
  const src = () => imageSrc(card(), 'hero');
  // The same rectangle the tile is drawn with, laid over the whole scan: the gold
  // line is the family (or card) rectangle, the blue line the part the cell shows.
  const identity = createMemo(() => printingIdentity(card()));

  return (
    <li class="cuts-row">
      <div class="cuts-pair">
        <a class="cuts-scan" href={src()} target="_blank" rel="noreferrer" title="Open the leftover scan">
          <img src={src()} alt="" loading="lazy" decoding="async" />
          <span
            class="cuts-rect"
            style={{
              left: `${geometry().rect.left * 100}%`,
              top: `${geometry().rect.top * 100}%`,
              width: `${geometry().rect.width * 100}%`,
              height: `${geometry().rect.height * 100}%`,
            }}
          />
          <span
            class="cuts-view"
            style={{
              left: `${geometry().visible.left * 100}%`,
              top: `${geometry().visible.top * 100}%`,
              width: `${geometry().visible.width * 100}%`,
              height: `${geometry().visible.height * 100}%`,
            }}
          />
        </a>
        <div class="cuts-tile">
          <CardTile card={card()} cut rank={props.rank} eagerLimit={0} />
        </div>
      </div>
      <div class="cuts-meta">
        <p class="cuts-name">
          {displayName(card())}
          <Show when={identity().tileLine}><em>{identity().tileLine}</em></Show>
        </p>
        <dl class="cuts-facts">
          <div><dt>layout</dt><dd>{geometry().layout}</dd></div>
          <div><dt>era</dt><dd>{geometry().era || 'unmatched'}</dd></div>
          <div><dt>window</dt><dd>{geometry().window}</dd></div>
          <Show when={geometry().fullArt}>
            <div><dt>full art</dt><dd>{geometry().fullArt}</dd></div>
          </Show>
          <div><dt>rectangle</dt><dd>{geometry().family}</dd></div>
          <div>
            <dt>numbers</dt>
            <dd class={statusTone(geometry().status)}>{geometry().status}</dd>
          </div>
          <div><dt>from</dt><dd>{geometry().source === 'card' ? 'the card row' : 'the family table'}</dd></div>
        </dl>
        <p class="cuts-note">{geometry().note}</p>
      </div>
    </li>
  );
}

/** The family table, with the measured rows and the provisional ones told apart. */
function FamilyList(props) {
  return (
    <section class="cuts-families" aria-label={props.title}>
      <h2>{props.title}</h2>
      <ul>
        <For each={props.rows}>
          {(row) => (
            <li>
              <span class="cuts-family-id">{row.id}</span>
              <span class="cuts-family-rect">
                {row.rect.left} / {row.rect.top} / {row.rect.width} / {row.rect.height}
              </span>
              <Show when={row.firstAttack}>
                <span class="cuts-family-rect">attack line {row.firstAttack}</span>
              </Show>
              <span class={statusTone(row.status)}>{row.status}</span>
              <Show when={row.inherits}>
                <span class="cuts-family-rect">draws the {row.inherits} numbers</span>
              </Show>
              <em class="cuts-family-note">{row.note}</em>
            </li>
          )}
        </For>
      </ul>
    </section>
  );
}

/**
 * Album-cut contact sheet: `?artist=<slug>` or `?set=<slug>`. A local review board —
 * a dev build or localhost only, never linked from anywhere a visitor would arrive.
 */
export default function ArtCutSheet() {
  usePageTitle('Album cuts · Pokoin');
  const [params, setParams] = useSearchParams();
  const open = cutsBoardOpen();
  const artist = () => String(params.artist || '').trim();
  const set = () => String(params.set || '').trim();
  const [rows, setRows] = createSignal([]);
  const [note, setNote] = createSignal('');
  const [pending, setPending] = createSignal(false);

  let wanted = '';
  createEffect(
    () => [open, artist(), set()],
    ([active, byArtist, bySet]) => {
      if (!active) return undefined;
      const key = byArtist ? `artist:${byArtist}` : (bySet ? `set:${bySet}` : '');
      wanted = key;
      setRows([]);
      if (!key) {
        setNote('Add ?artist=<slug> or ?set=<slug> to the address to lay out that artist’s or set’s cards.');
        setPending(false);
        return undefined;
      }
      setNote('');
      setPending(true);
      const load = byArtist
        ? fetchArtist(byArtist, { limit: CARD_LIMIT })
        : fetchExpansion({ slug: bySet, limit: CARD_LIMIT });
      load.then((data) => {
        if (wanted !== key) return;
        const cards = (data?.cards || []).filter((card) => card?.id);
        setRows(cards);
        if (!cards.length) setNote('No cards came back for that slug.');
        setPending(false);
      }).catch((err) => {
        if (wanted !== key) return;
        setNote(err?.message || 'The catalog request failed.');
        setPending(false);
      });
      return undefined;
    },
  );

  const shown = createMemo(() => rows().slice(0, ROW_LIMIT));

  /** The two slugs are the page's only state: the address stays the shareable one. */
  function apply(event) {
    event.preventDefault();
    const form = new FormData(event.currentTarget);
    const next = {
      artist: String(form.get('artist') || '').trim(),
      set: String(form.get('set') || '').trim(),
    };
    if (!next.artist) delete next.artist;
    if (!next.set) delete next.set;
    setParams(next);
  }

  const counts = createMemo(() => {
    const all = rows();
    // An item card is never cut to a painting: its tile shows the whole scan.
    return {
      total: all.length,
      painting: all.filter((card) => !isLandscapePrintName(card.name) && !isItemAlbumCard(card) && isFeatureAlbumArt(card)).length,
      landscape: all.filter((card) => isLandscapePrintName(card.name)).length,
    };
  });

  return (
    <div class="sanitize cuts-sheet">
      <BoardBar host={`local board · album cuts · ${REVISION}`} />

      <main class="sanitize-main">
        <p class="sanitize-kicker">Internal review board · {REVISION}</p>
        <h1>Album cuts</h1>
        <p class="sanitize-lead">
          Every card of one artist or one set, twice: the leftover scan with its picture
          rectangle drawn on it (gold: the rectangle, blue: the part the cell shows), and
          beside it the album tile exactly as the grid draws it. The numbers come from
          market/src/data/art-frame-families.js through market/src/art-cut.js — provisional
          rows are what still needs measuring.
        </p>

        <Show when={!open}>
          <p class="cuts-status">
            This board runs on a dev build or on localhost only. Run
            {' '}<code>npm run dev</code> in <code>solid/</code> and open
            {' '}<code>/artwork/cuts?artist=mitsuhiro-arita</code>.
          </p>
        </Show>

        <Show when={open}>
          <div class="cuts-body">
            <form class="cuts-form" onSubmit={apply}>
              <label>
                Artist slug
                <input name="artist" type="search" value={artist()} placeholder="mitsuhiro-arita" />
              </label>
              <label>
                Set slug
                <input name="set" type="search" value={set()} placeholder="base-set" />
              </label>
              <button class="btn" type="submit">Show cuts</button>
            </form>

            <Show when={note()}>
              <p class="cuts-status" role="status">{note()}</p>
            </Show>
            <Show when={pending()}>
              <p class="cuts-status" role="status">Reading the catalog…</p>
            </Show>

            <Show when={shown().length}>
              <p class="cuts-count">
                {counts().total} cards · {counts().painting} paintings take the two-row cell
                <Show when={counts().landscape}> · {counts().landscape} rotate instead</Show>
                <Show when={counts().total > shown().length}> · first {ROW_LIMIT} shown</Show>
              </p>
              <ul class="cuts-rows">
                <For each={shown()}>
                  {(card, rank) => <CutRow card={card} rank={rank()} />}
                </For>
              </ul>
            </Show>

            <FamilyList title="Frame families (one-row window)" rows={WINDOW_FAMILIES} />
            <FamilyList title="Full-art families (two-row cell)" rows={FULL_ART_FAMILIES} />
          </div>
        </Show>
      </main>

      <TestDock />
    </div>
  );
}
