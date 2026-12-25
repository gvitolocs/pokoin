import { createEffect, createMemo, createSignal, For, onCleanup, Show, untrack } from 'solid-js';
import { fetchPokoList, imageSrc } from '@market/api.js';
import { chatTime } from '@market/chat-format.js';
import { fetchCardTiles } from '@market/lists.js';
import { game } from '@market/game.js';
import { getSearchLang } from '@market/locale.js';
import {
  isSilverRefusal,
  pokoAnswerMetadata,
  pokoListBlock,
  pokoListGainLine,
  pokoListPeriods,
  pokoListQueryParams,
  pokoListRowTarget,
  pokoListSpreadLine,
} from '@market/poko-chat.js';
import { buyerCurrency } from '../stores/buyer.js';
import { priceUnit } from '../stores/price-unit.js';
import { authUid } from '../stores/auth.js';
import { markPokoAskRefused } from '../lib/poko-thread.js';
import { InfoCircleIcon, TrendIcon } from './pricer/icons.jsx';

/** Rows before "Show all N". The design shows five and offers the rest in place. */
const VISIBLE_ROWS = 5;

function text(value) {
  return String(value ?? '').trim();
}

function unique(list) {
  const out = [];
  for (const item of list) {
    const value = text(item);
    if (value && !out.includes(value)) out.push(value);
  }
  return out;
}

/** Every scan the catalogue knows for one tile, best first (a broken one steps down). */
function tileImageSources(tile, gameId) {
  if (!tile) return [];
  return unique([
    tile.homepageImageUrl,
    tile.tileImageUrl,
    tile.homepage_image_url,
    tile.imageUrl,
    tile.image_url,
    imageSrc(tile, 'grid', gameId),
  ]);
}

/** The card shape of the design, painted on the thumbnail itself: it is what a row shows
 *  while its scan is on its way and what it keeps when the catalogue has no picture, and a
 *  scan that has loaded paints over it. Nothing blinks back to an empty outline. */
function RowThumb(props) {
  const [step, setStep] = createSignal(0);
  const [broken, setBroken] = createSignal(false);
  const [shown, setShown] = createSignal('');
  const wanted = () => (
    broken() ? '' : props.sources()[Math.min(step(), Math.max(props.sources().length - 1, 0))] || ''
  );
  const src = () => shown() || wanted();
  // A row keeps the picture it has until the list can only offer it another address: a
  // period reload over the same cards therefore leaves the thumbnails standing.
  createEffect(() => props.sources().join('|'), (joined) => {
    const loaded = untrack(shown);
    if (loaded && joined.split('|').includes(loaded)) return;
    setStep(0);
    setBroken(false);
    setShown('');
  });

  function stepDown() {
    if (step() + 1 < props.sources().length) setStep(step() + 1);
    else setBroken(true);
  }

  return (
    <span class={['poko-list-thumb', { 'is-loaded': Boolean(shown()) }]}>
      <Show when={src()}>
        <img
          src={src()}
          alt=""
          loading="lazy"
          draggable="false"
          onError={() => { if (src() === wanted()) stepDown(); }}
          onLoad={(event) => {
            const url = event.currentTarget.getAttribute('src') || '';
            if (url !== wanted()) return;
            if (event.currentTarget.naturalWidth < 24) stepDown();
            else setShown(url);
          }}
        />
      </Show>
    </span>
  );
}

/** One price of a row: a link when it has a place to go, the digits alone when it does not. */
function RowAmount(props) {
  return (
    <Show when={props.href} fallback={<span class="poko-list-amount">{props.text}</span>}>
      <a
        class="poko-list-amount"
        href={props.href}
        target={props.external ? '_blank' : undefined}
        rel={props.external ? 'noopener noreferrer' : undefined}
      >
        {props.text}
      </a>
    </Show>
  );
}

function RowValues(props) {
  const currency = () => buyerCurrency() || '';
  const preferPkn = () => priceUnit() === 'pkn';
  const spread = () => props.variant === 'spread';
  const lines = () => (spread()
    ? pokoListSpreadLine(props.row.buy, props.row.sell)
    : pokoListGainLine(props.row.gain, { currency: currency(), preferPkn: preferPkn() }));
  const before = () => (spread() ? lines().buy : lines().from);
  const after = () => (spread() ? lines().sell : lines().to);
  // A spread price belongs to the store that states it, and only a store on the list of
  // stores can be its link; a gain is one Pokoin price measured twice, so both of its
  // sides go where the card's name goes.
  const buyHref = () => (spread() ? props.row.buy?.url || '' : props.row.target);
  const sellHref = () => (spread() ? props.row.sell?.url || '' : props.row.target);

  return (
    <Show when={before() || after()}>
      <span class="poko-list-value">
        <Show when={before()}>
          <span class="poko-list-side">
            <RowAmount text={before()} href={buyHref()} external={spread()} />
          </span>
        </Show>
        <Show when={after()}>
          {/* The arrow travels with the side it points at, so a wrapped line never
              starts with an orphan arrow. */}
          <span class="poko-list-side is-target">
            <Show when={before()}>
              <span class="poko-list-arrow" aria-hidden="true">→</span>
            </Show>
            <RowAmount text={after()} href={sellHref()} external={spread()} />
          </span>
        </Show>
      </span>
    </Show>
  );
}

function ListRow(props) {
  const row = () => props.row;
  const setLine = () => [row().setName, row().cardNumber].filter(Boolean).join(' · ');
  const href = () => row().target || undefined;

  return (
    <div class="poko-list-row">
      <span class="poko-list-rank">{row().rank}</span>
      {/* Picture and name are two links to one address: the name is the link a reader and a
          tab stop meet, the picture is the same place for a pointer and stays out of the
          accessibility tree, so the row is reachable once and not twice. */}
      <a class="poko-list-thumb-link" href={href()} aria-hidden="true" tabindex="-1">
        <RowThumb sources={props.sources} />
      </a>
      <span class="poko-list-copy">
        <a class="poko-list-name" href={href()}>{row().name}</a>
        <Show when={setLine()}>
          <span class="poko-list-set">{setLine()}</span>
        </Show>
        <RowValues row={row()} variant={props.variant} />
      </span>
      <Show when={row().chip}>
        <span class={['poko-list-chip', { 'is-down': row().chip.down }]}>{row().chip.label}</span>
      </Show>
    </div>
  );
}

/** Card scans arrive by id and by nothing else: the tiles lookup is the list's one
 *  picture source, so an address in the answer is never loaded as an image. */
function useRowImages(rows) {
  const [tiles, setTiles] = createSignal({});
  const ids = createMemo(() => unique(rows().map((row) => row.cardId).filter(Boolean)).join(','));
  createEffect(ids, (joined) => {
    if (!joined) return;
    let live = true;
    fetchCardTiles(joined.split(','), { game: game().id })
      .then((list) => {
        if (!live) return;
        // Tiles are added to what an earlier read already found, so a reload that comes
        // back short of one card cannot take that card's picture away.
        const byId = { ...tiles() };
        for (const tile of list || []) {
          const id = text(tile?.id || tile?.card_id);
          if (id) byId[id] = tile;
        }
        setTiles(byId);
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  });
  return (row) => tileImageSources(tiles()[row.cardId], game().id);
}

/**
 * The ranked-list answer of Poko Pro AI: a card of the thread, beside the answer's own
 * bubble rather than inside it, so the design's frame is the only frame there is. Mounted
 * by both the chat dock and /messages, so the markup lives once.
 *
 * Everything the card draws was read out of the answer by `pokoListBlock` first: the rows
 * here are copies with bounds on their text, prices whose currency the list can name and
 * links that go where this site and its two stores live.
 *
 * A block that carries `windows` offers its periods: choosing one reloads the rows in
 * place and keeps the card's height while the answer is on its way. An answer without a
 * well-formed block renders nothing here — its text bubble is the whole answer.
 */
export default function ChatRankedList(props) {
  const base = createMemo(() => pokoListBlock(props.event));
  const [expanded, setExpanded] = createSignal(false);
  const [picked, setPicked] = createSignal(0);
  // Periods reload once per card: what came back stays until this card leaves the thread.
  const [loaded, setLoaded] = createSignal({});
  const [busy, setBusy] = createSignal(false);
  const [failed, setFailed] = createSignal(0);
  const list = createMemo(() => (picked() && loaded()[picked()]) || base());
  // A row keeps its place in the DOM across a reload by the card it names, so a new
  // answer for the same card does not rebuild the rows, reload their scans or drop focus.
  const rows = createMemo(() => (list()?.rows || []).map((row) => ({
    ...row,
    key: row.cardId || `${row.rank}|${row.name}`,
    target: pokoListRowTarget(row, { language: getSearchLang(), gameId: game().id }),
  })));
  const sourcesFor = useRowImages(rows);
  const periods = createMemo(() => pokoListPeriods(list()));
  const shownDays = () => picked() || (periods().find((row) => row.selected) || {}).days || 0;
  const visible = () => (expanded() ? rows() : rows().slice(0, VISIBLE_ROWS));
  const moreRows = () => rows().length > VISIBLE_ROWS;
  const moreLabel = () => `Show all ${list().total || rows().length}`;

  let running = null;
  function stopRunning() {
    if (!running) return;
    running.abort();
    running = null;
  }
  onCleanup(stopRunning);

  async function ask(days, signal) {
    // The preview answers from its own blocks; nothing reaches the network for it.
    if (props.previewList) return props.previewList(days);
    const token = await props.getBearer?.();
    if (!token) throw new Error('Sign in to reload this list.');
    return fetchPokoList(token, pokoListQueryParams(base(), days), { signal });
  }

  async function choose(days) {
    if (!days || busy()) return;
    if (loaded()[days]) {
      setFailed(0);
      setPicked(days);
      return;
    }
    if (days === shownDays()) return;
    stopRunning();
    const controller = typeof AbortController === 'function' ? new AbortController() : null;
    running = controller;
    setFailed(0);
    setBusy(true);
    try {
      const result = await ask(days, controller?.signal);
      const next = pokoListBlock({ metadata: pokoAnswerMetadata(result) });
      if (!next) throw new Error('The answer was not a list.');
      setLoaded({ ...loaded(), [days]: next });
      setPicked(days);
    } catch (err) {
      // Superseded or gone: no line, since nothing of this card is on screen to read it.
      if (controller?.signal.aborted) return;
      if (isSilverRefusal(err)) {
        markPokoAskRefused(authUid());
        return;
      }
      setFailed(days);
    } finally {
      if (running === controller) running = null;
      setBusy(false);
    }
  }

  return (
    <Show when={base()}>
      <div class="poko-list-frame">
        <div class={['poko-list', { 'is-loading': busy() }]} aria-busy={String(busy())}>
          <div class="poko-list-head">
            <span class="poko-list-title">
              <TrendIcon size={18} class="poko-list-title-icon" />
              <strong>{list().title}</strong>
            </span>
            <Show
              when={periods().length}
              fallback={(
                <Show when={list().window}>
                  <span class="poko-list-window">{list().window}</span>
                </Show>
              )}
            >
              <div class="poko-list-periods" role="group" aria-label="List period">
                <For each={periods()}>
                  {(row) => (
                    <button
                      type="button"
                      aria-pressed={String(row.days === shownDays())}
                      disabled={busy()}
                      onClick={() => choose(row.days)}
                    >
                      {row.label}
                    </button>
                  )}
                </For>
              </div>
            </Show>
          </div>
          <Show when={failed()}>
            <p class="poko-list-error" role="alert">
              Could not load that period.{' '}
              <button type="button" class="poko-list-retry" onClick={() => choose(failed())}>Try again.</button>
            </p>
          </Show>
          <For each={visible()} keyed={(row) => row.key}>
            {/* A keyed `For` hands its callback an accessor, as the thread loops do: the item is
                read through it, so a row that is rekeyed by a new period updates in place. */}
            {(row) => (
              <ListRow
                row={row()}
                variant={list().variant}
                sources={() => sourcesFor(row())}
              />
            )}
          </For>
          <Show when={list().footnote || moreRows()}>
            <div class="poko-list-foot">
              <Show when={list().footnote}>
                <span class="poko-list-note">
                  <InfoCircleIcon size={14} />
                  {list().footnote}
                </span>
              </Show>
              <Show when={moreRows()}>
                <button
                  type="button"
                  class="poko-list-more"
                  aria-expanded={String(expanded())}
                  onClick={() => setExpanded((value) => !value)}
                >
                  {expanded() ? 'Show less' : moreLabel()}
                </button>
              </Show>
            </div>
          </Show>
        </div>
        <Show when={chatTime(props.event?.createdAt)}>
          <time>{chatTime(props.event?.createdAt)}</time>
        </Show>
      </div>
    </Show>
  );
}
