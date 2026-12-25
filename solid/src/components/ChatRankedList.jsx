import { createEffect, createMemo, createSignal, For, onCleanup, Show } from 'solid-js';
import { fetchPokoList, imageSrc } from '@market/api.js';
import { chatImageSources } from '@market/chat-listing.js';
import { chatTime } from '@market/chat-format.js';
import { fetchCardTiles } from '@market/lists.js';
import { game, publicGamePath } from '@market/game.js';
import {
  isSilverRefusal,
  pokoAnswerMetadata,
  pokoListBlock,
  pokoListGainLine,
  pokoListPeriods,
  pokoListQueryParams,
  pokoListSpreadLine,
  pokoListStoreUrl,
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

function numberOr(value, fallback) {
  const amount = Number(value);
  return Number.isFinite(amount) ? amount : fallback;
}

/** `+165.8%`, `0.0%`, `-4.2%`. The chip's own sign is the direction. */
function chipLabel(chip) {
  const pct = Number(chip?.pct);
  if (!Number.isFinite(pct)) return '';
  return `${pct > 0 ? '+' : ''}${pct.toFixed(1)}%`;
}

function rowView(row, index) {
  const cardId = text(row.cardId);
  const href = text(row.link || row.path);
  const setLine = [text(row.setName), text(row.cardNumber)].filter(Boolean).join(' · ');
  return {
    cardId,
    rank: numberOr(row.rank, index + 1),
    name: text(row.name),
    setLine,
    // The Pokoin card page: what the row's own link and its prices both point at.
    target: href ? publicGamePath(href, game().id) : (cardId ? `/marketplace/en/cards/${cardId}` : ''),
    image: text(row.image),
    pct: chipLabel(row.chip),
    down: Number(row.chip?.pct) < 0,
    gain: row.gain && typeof row.gain === 'object' ? row.gain : null,
    buy: row.buy && typeof row.buy === 'object' ? row.buy : null,
    sell: row.sell && typeof row.sell === 'object' ? row.sell : null,
  };
}

/** Card scans arrive by id: the block sends none, so one batched tiles call fills the column. */
function useRowImages(rows) {
  const [tiles, setTiles] = createSignal({});
  const ids = createMemo(() => unique(rows().map((row) => row.cardId).filter(Boolean)).join(','));
  createEffect(ids, (joined) => {
    if (!joined) return;
    let live = true;
    fetchCardTiles(joined.split(','), { game: game().id })
      .then((list) => {
        if (!live) return;
        const byId = {};
        for (const tile of list || []) {
          const id = text(tile?.id || tile?.card_id);
          if (id && !byId[id]) byId[id] = tile;
        }
        setTiles(byId);
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  });
  return (row) => unique([
    ...chatImageSources({ imageUrl: row.image }),
    ...tileImageSources(tiles()[row.cardId], game().id),
  ]);
}

function RowThumb(props) {
  const [step, setStep] = createSignal(0);
  const [broken, setBroken] = createSignal(false);
  // The rows swap when a period loads, so a stepped-down or broken scan is forgotten
  // with the row it belonged to.
  createEffect(() => props.sources().join('|'), () => {
    setStep(0);
    setBroken(false);
  });
  const src = () => (broken() ? '' : props.sources()[Math.min(step(), Math.max(props.sources().length - 1, 0))] || '');

  function onError() {
    if (step() + 1 < props.sources().length) setStep(step() + 1);
    else setBroken(true);
  }

  return (
    <span class={['poko-list-thumb', { 'is-empty': !src() }]} aria-hidden="true">
      <Show when={src()}>
        <img
          src={src()}
          alt=""
          loading="lazy"
          draggable="false"
          onError={onError}
          onLoad={(event) => {
            if (event.currentTarget.naturalWidth > 0 && event.currentTarget.naturalWidth < 24) onError();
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
  // A spread price belongs to the store that states it; a gain is one Pokoin price
  // measured twice, so both of its sides go where the card's name goes.
  const buyHref = () => (spread() ? pokoListStoreUrl(props.row.buy?.url) : props.row.target);
  const sellHref = () => (spread() ? pokoListStoreUrl(props.row.sell?.url) : props.row.target);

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
  const label = () => [row().name, row().setLine].filter(Boolean).join(', ');

  return (
    <div class="poko-list-row">
      <span class="poko-list-rank" aria-hidden="true">{row().rank}</span>
      {/* One link, over the picture and the name: the set line and the chip are text,
          and the prices beside them are links of their own. */}
      <a class="poko-list-card" href={row().target || undefined} aria-label={label()}>
        <RowThumb sources={props.sources} />
        <span class="poko-list-name">{row().name}</span>
      </a>
      <Show when={row().setLine}>
        <span class="poko-list-set">{row().setLine}</span>
      </Show>
      <RowValues row={row()} variant={props.variant} />
      <Show when={row().pct}>
        <span class={['poko-list-chip', { 'is-down': row().down }]} aria-hidden="true">{row().pct}</span>
      </Show>
    </div>
  );
}

/**
 * The ranked-list answer of Poko Pro AI: a card of the thread, beside the answer's own
 * bubble rather than inside it, so the design's frame is the only frame there is. Mounted
 * by both the chat dock and /messages, so the markup lives once.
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
  const rows = createMemo(() => (list()?.rows || []).map(rowView));
  const sourcesFor = useRowImages(rows);
  const periods = createMemo(() => pokoListPeriods(list()));
  const shownDays = () => picked() || (periods().find((row) => row.selected) || {}).days || 0;
  const visible = () => (expanded() ? rows() : rows().slice(0, VISIBLE_ROWS));
  const hidden = () => Math.max(0, rows().length - VISIBLE_ROWS);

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
          <For each={visible()}>
            {(row) => (
              <ListRow
                row={row}
                variant={list().variant}
                sources={() => sourcesFor(row)}
              />
            )}
          </For>
          <Show when={list().footnote || hidden() > 0}>
            <div class="poko-list-foot">
              <Show when={list().footnote}>
                <span class="poko-list-note">
                  <InfoCircleIcon size={14} />
                  {list().footnote}
                </span>
              </Show>
              <Show when={hidden() > 0}>
                <button type="button" class="poko-list-more" onClick={() => setExpanded((value) => !value)}>
                  {expanded() ? 'Show less' : `Show all ${rows().length}`}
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
