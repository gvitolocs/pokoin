import { createEffect, createMemo, createSignal, For, Show } from 'solid-js';
import { imageSrc } from '@market/api.js';
import { chatImageSources } from '@market/chat-listing.js';
import { fetchCardTiles } from '@market/lists.js';
import { game, publicGamePath } from '@market/game.js';
import { pokoListBlock, pokoListGainLine, pokoListSpreadLine } from '@market/poko-chat.js';
import { buyerCurrency } from '../stores/buyer.js';
import { priceUnit } from '../stores/price-unit.js';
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
    href: href ? publicGamePath(href, game().id) : (cardId ? `/marketplace/en/cards/${cardId}` : ''),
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
  const src = () => (broken() ? '' : props.sources()[Math.min(step(), Math.max(props.sources().length - 1, 0))] || '');

  function onError() {
    if (step() + 1 < props.sources().length) setStep(step() + 1);
    else setBroken(true);
  }

  return (
    <span class="poko-list-thumb" aria-hidden="true">
      <Show when={src()} fallback={<span class="chat-tag-ph" />}>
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

function RowValues(props) {
  const currency = () => buyerCurrency() || '';
  const preferPkn = () => priceUnit() === 'pkn';
  const gain = () => pokoListGainLine(props.row.gain, { currency: currency(), preferPkn: preferPkn() });
  const spread = () => pokoListSpreadLine(props.row.buy, props.row.sell);

  return (
    <Show
      when={props.variant === 'price-gain'}
      fallback={(
        <Show when={spread().buy || spread().sell}>
          <span class="poko-list-value">
            <Show when={spread().buy}>{spread().buy}</Show>
            <Show when={spread().buy && spread().sell}>
              <span class="poko-list-arrow" aria-hidden="true">→</span>
              <span class="is-target">{spread().sell}</span>
            </Show>
          </span>
        </Show>
      )}
    >
      <Show when={gain().from || gain().to}>
        <span class="poko-list-value">
          <Show when={gain().from}>{gain().from}</Show>
          <Show when={gain().from && gain().to}>
            <span class="poko-list-arrow" aria-hidden="true">→</span>
          </Show>
          <Show when={gain().to}>
            <span class="is-target">{gain().to}</span>
          </Show>
        </span>
      </Show>
    </Show>
  );
}

function ListRow(props) {
  const row = () => props.row;
  const label = () => [row().name, row().setLine, row().pct].filter(Boolean).join(', ');

  return (
    <a class="poko-list-row" href={row().href || undefined} aria-label={label()}>
      <span class="poko-list-rank" aria-hidden="true">{row().rank}</span>
      <RowThumb sources={props.sources} />
      <span class="poko-list-copy">
        <span class="poko-list-name">{row().name}</span>
        <Show when={row().setLine}>
          <span class="poko-list-set">{row().setLine}</span>
        </Show>
        <RowValues row={row()} variant={props.variant} />
      </span>
      <Show when={row().pct}>
        <span class={['poko-list-chip', { 'is-down': row().down }]} aria-hidden="true">{row().pct}</span>
      </Show>
    </a>
  );
}

/**
 * The ranked-list block of a Poko answer: header, up to five card rows, footnote.
 * Mounted by both the chat dock and /messages, so the bubble markup lives once.
 * An answer without a well-formed block renders nothing here — its text bubble is
 * the whole answer, exactly as before the block existed.
 */
export default function ChatRankedList(props) {
  const block = createMemo(() => pokoListBlock(props.event));
  const [expanded, setExpanded] = createSignal(false);
  const rows = createMemo(() => (block()?.rows || []).map(rowView));
  const sourcesFor = useRowImages(rows);
  const visible = () => (expanded() ? rows() : rows().slice(0, VISIBLE_ROWS));
  const hidden = () => Math.max(0, rows().length - VISIBLE_ROWS);

  return (
    <Show when={block()}>
      {(list) => (
        <div class="poko-list">
          <div class="poko-list-head">
            <span class="poko-list-title">
              <TrendIcon size={18} class="poko-list-title-icon" />
              <strong>{list().title}</strong>
            </span>
            <Show when={list().window}>
              <span class="poko-list-window">{list().window}</span>
            </Show>
          </div>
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
      )}
    </Show>
  );
}
