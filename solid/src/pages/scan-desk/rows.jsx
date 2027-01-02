import { createEffect, createMemo, createSignal, For, onSettled, Show, untrack } from 'solid-js';
import { fetchExactNameCards, imageSrc, preferFullImage } from '@market/api.js';
import { GAMES, game, gameIdFromHost, publicGamePath } from '@market/game.js';
import { hasCardmarketGame, suggestMetaParts, suggestNameLines } from '@market/identity.js';
import { priceGame } from '@market/inventory-price.js';
import { cardReference, writeListingDrag } from '@market/chat-listing.js';
import { conditionChipSrc, rarityIconSrc } from '@market/listing-meta.js';
import { flagSrc } from '@market/locale.js';
import { boxMenuItems } from './defaults-state.js';
import {
  artworkVersionLabel,
  artworkVersionShortLabel,
  candidatesForPrintFamily,
  currentMatchesLanguageBucket,
  mergeArtworkCandidates,
  preferArtworkPrinting,
  remapListingLanguage,
  resolveArtworkRemap,
  shouldRemapArtwork,
  sortArtworkVersions,
} from '@market/scan-artwork-versions.js';
import {
  candidateList,
  FINISHES,
  LANGUAGES,
  PROBLEM_LABEL,
  normalizeScanFinish,
  scanFinishOptions,
  quantityFieldCommit,
  slotText,
} from '@market/scan-model.js';
import { DRAFT_HOTKEY_LEGEND, dispatchDraftHotkey, draftLegendActive } from '@market/scan-shortcuts.js';
import { formatSellerPrice, priceInputFromPkn, sellerListCurrency } from '@market/seller-currency.js';
import { evaluatePriceExpression, hasPriceExpression } from '@market/price-calc.js';
import ExpansionMark from '../../components/ExpansionMark.jsx';
import { LangToggle, PrintLangToggle } from '../../components/SearchToggles.jsx';
import ThumbZoom from '../../components/ThumbZoom.jsx';
import { createLiveSuggest } from '../../lib/live-suggest.js';
import { accountProfile } from '../../stores/account.js';
import { uploadChatPhoto } from '@market/chat-client.js';
import { MAX_LISTING_PHOTOS, photoFileToJpeg } from '@market/user-photos.js';
import { authUser, getBearer } from '../../stores/auth.js';
import { useDialogFocusTrap } from '../../lib/a11y.js';
import { scanOwnerBook } from './duplicate-book.js';
import { scanDuplicateNote } from './duplicates.js';
import { priceFieldBlur } from './price-run.js';
import { PriceFallbackAlert, ScanConditionPicker, ScanFlagPicker, ScanRarityPicker, ScanSlotPicker, SlotBadge } from './pickers.jsx';
import { loadVersionSet } from './version-sets.js';
import { watch } from './watch.js';

function thumbFor(cardId, name, imageUrl, rowGame) {
  if (!cardId) return { thumb: '', hero: '' };
  const card = { id: cardId, card_id: cardId, name, imageUrl };
  try {
    return {
      thumb: imageSrc(card, 'suggest', rowGame),
      // Full-resolution leftover JPEG for the hover zoom (falls back to thumb).
      hero: imageSrc(card, 'hero', rowGame),
    };
  } catch (_) {
    return { thumb: '', hero: '' };
  }
}

const SCAN_GAMES = Object.values(GAMES);

function suggestHeroSrc(card, fallbackGame = gameIdFromHost()) {
  if (!card) return '';
  const id = String(card.id || card.cardId || '').trim();
  const raw = card.image || card.imageUrl || '';
  if (id) {
    try {
      const hero = imageSrc({ id, card_id: id, name: card.name, imageUrl: raw }, 'hero', priceGame(card, fallbackGame));
      if (hero) return hero;
    } catch (_) { /* fall back */ }
  }
  return preferFullImage(raw) || raw;
}

function handleThumbError(event, fallbackUrl) {
  const img = event.currentTarget;
  const fallback = String(fallbackUrl || '').trim();
  if (!fallback || img.dataset.fallbackApplied === '1' || img.src === fallback) return;
  img.dataset.fallbackApplied = '1';
  img.src = fallback;
}

/** Same-artwork printing select; remaps the row to the printing its language implies. */
function ArtworkVersionSelect(props) {
  const [printings, setPrintings] = createSignal(null);
  const remapTried = props.remapTried;
  // The row language picks the printing. Batch language is only the fallback.
  const listingLanguage = () => remapListingLanguage(props.row.language, props.preferredLanguage);

  watch(
    () => [
      props.row.id,
      String(props.row.cardId || '').trim(),
      String(props.row.cardName || '').trim(),
      props.row.nationality,
      props.row.language,
      props.closed,
      listingLanguage(),
    ],
    ([id, cardId, cardName, , , closed, lang]) => {
      let cancelled = false;
      if (!cardId) {
        setPrintings(null);
        return undefined;
      }
      (async () => {
        const rowGame = priceGame(props.row, gameIdFromHost());
        if (rowGame !== 'pokemon') {
          setPrintings([]);
          return;
        }
        const data = await loadVersionSet(cardId, rowGame);
        if (cancelled) return;
        let rows = sortArtworkVersions(data?.printings || [], lang);
        setPrintings(rows);
        if (closed) return;
        const tryKey = `${id}\0${lang}\0${cardId}`;
        if (remapTried.has(tryKey)) return;
        remapTried.add(tryKey);
        let preferred = null;
        if (shouldRemapArtwork(rows, cardId, lang)) {
          preferred = preferArtworkPrinting(rows, cardId, lang);
        } else if (!currentMatchesLanguageBucket(rows, cardId, lang) && cardName) {
          // CLIP often misses a JP/CN sibling that still exists under the same
          // English name (Wondrous Patch → Nihil Zero). Exact-name fills that gap.
          const nameRows = await fetchExactNameCards(cardName, { game: rowGame }).catch(() => []);
          if (cancelled) return;
          if (nameRows.length) {
            const merged = mergeArtworkCandidates(rows, nameRows);
            rows = sortArtworkVersions(merged, lang);
            setPrintings(rows);
            preferred = resolveArtworkRemap({
              clipPrintings: data?.printings || [],
              namePrintings: nameRows,
              currentId: cardId,
              listingLanguage: lang,
            });
          }
        }
        const nextId = String(preferred?.id || preferred?.card_id || '');
        if (nextId && nextId !== cardId && !cancelled && !props.remapTried.has(tryKey + "\0picked")) props.onPick(nextId, preferred);
      })();
      return () => { cancelled = true; };
    },
  );

  const fallback = () => [props.row.setName, props.row.collectorNumber].filter(Boolean).join(' · ');
  const value = () => {
    const list = printings() || [];
    return list.some((p) => String(p.id) === String(props.row.cardId))
      ? String(props.row.cardId)
      : String(list[0]?.id ?? '');
  };
  return (
    <Show when={!props.closed && props.row.cardId} fallback={<em>{fallback()}</em>}>
      <Show when={printings()} fallback={<em>{fallback() || '…'}</em>}>
        <Show
          when={printings().length > 1}
          fallback={<em>{printings()[0] ? artworkVersionLabel(printings()[0]) : fallback()}</em>}
        >
          <label class="c-version-wrap">
            <span class="c-version-tag">Version</span>
            <select
              class="c-version"
              value={value()}
              aria-label="Artwork version"
                            title="Same artwork — pick which printing to list"
              onChange={(e) => {
                const nextId = e.currentTarget.value;
                const picked = (printings() || []).find((p) => String(p.id) === String(nextId)) || null;
                props.onPick(nextId, picked);
              }}
            >
              <For each={printings()}>
                {(printing) => <option value={String(printing.id)}>{artworkVersionShortLabel(printing)}</option>}
              </For>
            </select>
          </label>
        </Show>
      </Show>
    </Show>
  );
}

function CandidateAlts(props) {
  const raw = () => candidateList(props.row);
  const [mapped, setMapped] = createSignal(untrack(raw));
  const lang = () => props.preferredLanguage || props.row.language || 'EN';

  watch(
    () => [props.row.id, lang(), raw().map((c) => c.cardId).join(',')],
    ([, language, ids]) => {
      let cancelled = false;
      if (!ids) {
        setMapped([]);
        return undefined;
      }
      const rowGame = priceGame(props.row, gameIdFromHost());
      if (rowGame !== 'pokemon') {
        setMapped(untrack(raw));
        return undefined;
      }
      Promise.all(untrack(raw).map(async (cand) => {
        const data = await loadVersionSet(cand.cardId, rowGame);
        const rows = sortArtworkVersions(data?.printings || [], language);
        if (!rows.length) return cand;
        const preferred = preferArtworkPrinting(rows, cand.cardId, language);
        if (!preferred) return cand;
        return {
          ...cand,
          cardId: String(preferred.id || preferred.card_id || cand.cardId),
          name: preferred.name || cand.name,
          setName: preferred.set_name || preferred.setName || preferred.set || cand.setName,
          number: preferred.card_number || preferred.collector_number || preferred.number || cand.number,
          nationality: preferred.nationality || cand.nationality || '',
        };
      })).then((next) => {
        if (cancelled) return;
        const seen = new Set();
        const unique = next.filter((c) => {
          const id = String(c.cardId || '');
          if (!id || seen.has(id)) return false;
          seen.add(id);
          return true;
        });
        setMapped(candidatesForPrintFamily(unique, language));
      });
      return () => { cancelled = true; };
    },
  );

  return (
    <Show when={mapped().length}>
      <span class="c-cands">
        <For each={mapped().slice(0, 4)}>
          {(cand, i) => (
            <button
              type="button"
              class={cand.cardId === props.row.cardId ? 'on' : ''}
              onClick={() => props.onPick(cand.cardId, cand)}
              title={`Alt+${i() + 1}`}
            >
              <b>{i() + 1}</b> {cand.setName || cand.name} {cand.number}
              <Show when={cand.score != null}><i>{Math.round(cand.score * 100)}%</i></Show>
            </button>
          )}
        </For>
      </span>
    </Show>
  );
}

const FLAG_FIELDS = ['firstEdition', 'signed', 'altered'];
const FLAG_SHORT = { firstEdition: '1st', signed: 'S', altered: 'A' };

/** The tooltip of a location cell: where inside the box this card sits. */
export function slotTitle(slot) {
  if (!slot) return undefined;
  return `Position ${slot.start}${slot.end > slot.start ? `–${slot.end}` : ''} inside the box`;
}

/** What a row still needs, and how loudly it says so. */
export function recognitionState(row, { problem = '', hidePrice = false } = {}) {
  let label = 'Matched';
  if (row.status === 'submitted') label = hidePrice ? 'Collected' : 'Listed';
  else if (problem) label = PROBLEM_LABEL[problem] || problem;
  else if (row.recognitionState === 'manual') label = 'Manual';
  else if (row.reviewed && row.recognitionState !== 'matched') label = 'Checked';
  let tone = 'ok';
  if (row.status === 'submitted') tone = 'ok';
  else if (problem === 'no_printing') tone = 'bad';
  else if (problem) tone = 'warn';
  return { label, tone };
}

/**
 * The queue row's art: the catalog thumbnail with the hover zoom, plus the photo
 * the phone took while the printing is still in question. Draggable into chat.
 */
function scanCardHref(row) {
  const id = String(row?.cardId || '').trim();
  if (!id) return '';
  const path = `/marketplace/en/cards/${encodeURIComponent(id)}`;
  const rowGame = priceGame(row, game().id);
  return publicGamePath(path, rowGame) || path;
}

export function CardThumb(props) {
  const row = () => props.row;
  const rowGame = () => priceGame(row(), gameIdFromHost());
  const thumbArt = createMemo(() => thumbFor(row().cardId, row().cardName, row().imageUrl, rowGame()));
  const zoomSrc = () => thumbArt().hero || thumbArt().thumb || row().imageUrl || '';
  const thumbFallback = () => row().imageUrl || thumbArt().hero || '';
  const cardHref = () => scanCardHref(row());
  const showShot = () => !props.closed
    && (row().recognitionState === 'ambiguous' || row().recognitionState === 'unmatched');
  return (
    <span
      class="c-art"
      draggable={String(Boolean(row().cardId || row().cardName))}
      onDragStart={(event) => {
        const r = row();
        if (!r.cardId && !r.cardName) return;
        writeListingDrag(event, cardReference({
          id: r.cardId,
          name: r.cardName,
          imageUrl: r.imageUrl || zoomSrc() || thumbArt().thumb,
          canonicalPath: scanCardHref(r),
        }));
      }}
    >
      <Show when={showShot() && props.image && props.image !== 'none'}>
        <ThumbZoom src={props.image} full={false} alt="Scanned card" allowNarrow delayMs={60} maxHeight={540}>
          <img class="scan-shot" src={props.image} alt="Scanned card" data-morph={String(row().id)} />
        </ThumbZoom>
      </Show>
      <Show when={thumbArt().thumb || row().imageUrl} fallback={<span class="art-empty" />}>
        <Show
          when={cardHref()}
          fallback={(
            <ThumbZoom
              src={zoomSrc()}
              full={Boolean(thumbArt().hero || preferFullImage(row().imageUrl))}
              alt={row().cardName || ''}
              allowNarrow
              delayMs={60}
              maxHeight={560}
            >
              <img
                src={thumbArt().thumb || row().imageUrl}
                alt=""
                loading="lazy"
                data-morph={String(row().id)}
                onError={(e) => handleThumbError(e, thumbFallback())}
              />
            </ThumbZoom>
          )}
        >
          {(href) => (
            <a
              class="c-art-link"
              href={href()}
              target="_blank"
              rel="noopener noreferrer"
              aria-hidden="true"
              tabindex={-1}
              title={`Open ${row().cardName || 'card'} page`}
              onClick={(event) => event.stopPropagation()}
            >
              <ThumbZoom
                src={zoomSrc()}
                full={Boolean(thumbArt().hero || preferFullImage(row().imageUrl))}
                alt={row().cardName || ''}
                allowNarrow
                delayMs={60}
                maxHeight={560}
              >
                <img
                  src={thumbArt().thumb || row().imageUrl}
                  alt={row().cardName || ''}
                  loading="lazy"
                  data-morph={String(row().id)}
                  onError={(e) => handleThumbError(e, thumbFallback())}
                />
              </ThumbZoom>
            </a>
          )}
        </Show>
      </Show>
    </span>
  );
}

/**
 * What the card is: its name (or the search that picks a printing for a row the
 * scanner could not read), the same-artwork version select, the candidate
 * printings and the "already listed elsewhere" note.
 */
export function CardIdentity(props) {
  const row = () => props.row;
  const unidentified = () => !props.closed && !row().cardId;
  const showCandidates = () => !props.closed && (row().recognitionState === 'ambiguous' || row().recognitionState === 'unmatched');
  const remapLang = () => remapListingLanguage(row().language, props.preferredLanguage);
  const pick = (id, printing) => {
    props.onPick(id, printing);
    props.onReplaceDone();
  };
  // The same copy already listed from Card Rails / CardTrader / Cardmarket:
  // a warning only, the submit is unchanged (docs/INVENTORY_ORIGIN.md).
  const duplicateNote = createMemo(() => scanDuplicateNote(
    scanOwnerBook(authUser()?.uid || accountProfile()?.uid || '', priceGame(row(), gameIdFromHost())),
    row(),
  ));
  const rowGame = () => priceGame(row(), gameIdFromHost());
  const cardTitle = () => row().cardName || (row().cardId ? `#${row().cardId}` : 'Not identified');
  return (
    <span class="c-card" data-morph-text="true">
      <Show
        when={unidentified()}
        fallback={(
          <span class="c-card-head">
            <Show
              when={scanCardHref(row())}
              fallback={<strong>{cardTitle()}</strong>}
            >
              {(href) => (
                <a
                  class="c-card-jump"
                  href={href()}
                  target="_blank"
                  rel="noopener noreferrer"
                                    title={`Open ${cardTitle()} page`}
                  onClick={(event) => event.stopPropagation()}
                >
                  {cardTitle()}
                </a>
              )}
            </Show>
            <Show when={rowGame() !== 'pokemon'}>
              <span class="scan-game-badge">{GAMES[rowGame()]?.name || rowGame()}</span>
            </Show>
            <Show when={row().cardId && props.onOpenMarketSource}>
              <span class="c-card-jumps" aria-label="Open on marketplace">
                <Show when={hasCardmarketGame(rowGame())}>
                  <button
                    type="button"
                    class="c-jump-pill is-cm"
                                        title="Open on Cardmarket"
                    onClick={(event) => {
                      event.stopPropagation();
                      props.onOpenMarketSource('cardmarket');
                    }}
                  >
                    CM ↗
                  </button>
                </Show>
                <button
                  type="button"
                  class="c-jump-pill is-ct"
                                    title="Open on CardTrader"
                  onClick={(event) => {
                    event.stopPropagation();
                    props.onOpenMarketSource('cardtrader');
                  }}
                >
                  CT ↗
                </button>
                <button
                  type="button"
                  class="c-jump-pill is-tp"
                                    title="Open on TCGplayer"
                  onClick={(event) => {
                    event.stopPropagation();
                    props.onOpenMarketSource('tcgplayer');
                  }}
                >
                  TP ↗
                </button>
              </span>
            </Show>
          </span>
        )}
      >
        <ReplacePrinting inline game={rowGame()} onPick={pick} onClose={() => props.onReplaceDone()} seed="" />
      </Show>
      <ArtworkVersionSelect
        row={row()}
        closed={props.closed}
        preferredLanguage={remapLang()}
        remapTried={props.remapTried}
        onPick={(id, printing) => props.onPick(id, printing)}
      />
      <Show when={showCandidates()}>
        <CandidateAlts row={row()} preferredLanguage={remapLang()} onPick={(id) => props.onPick(id)} />
      </Show>
      <Show when={props.replacing && !unidentified()}>
        <ReplacePrinting game={rowGame()} onPick={pick} onClose={() => props.onReplaceDone()} seed={untrack(() => row().cardName)} />
      </Show>
      <Show when={duplicateNote()}>
        <small class="scan-dup-note" role="note" title={duplicateNote()}>{duplicateNote()}</small>
      </Show>
    </span>
  );
}

/** The tick box of a row the seller picked to price together, with its number. */
export function PickBox(props) {
  let shiftOnCheck = false;
  return (
    <Show when={props.onTogglePick} fallback={props.index + 1}>
      <label class="c-pick" onPointerDown={(event) => { shiftOnCheck = Boolean(event.shiftKey); }}>
        <input
          type="checkbox"
          checked={Boolean(props.picked)}
          aria-label={`Select ${props.row.cardName || 'row'} for pricing`}
          onChange={() => {
            const shift = shiftOnCheck;
            shiftOnCheck = false;
            props.onTogglePick({ shift });
          }}
        />
        <span>{props.index + 1}</span>
      </label>
    </Show>
  );
}

/** Listing language. The full list: an expansion remap follows the print. */
export function LanguageControl(props) {
  const langValue = () => (LANGUAGES.includes(props.row.language) ? props.row.language : (props.row.language || 'EN'));
  return (
    <Show
      when={!props.closed}
      fallback={<img class="scan-lang-flag" src={flagSrc(langValue())} alt="" title={langValue()} width="18" height="18" />}
    >
      <ScanFlagPicker
        compact
        value={langValue()}
                triggerClass="scan-icon-select"
        onChange={(language) => props.onPatch({ language })}
      />
    </Show>
  );
}

/** Condition, on the grade chip the listing shows. */
export function ConditionControl(props) {
  return (
    <Show
      when={!props.closed}
      fallback={<img class="scan-cond-chip" src={conditionChipSrc(props.row.condition)} alt="" title={props.row.condition} width="28" height="20" />}
    >
      <ScanConditionPicker
        compact
        value={props.row.condition}
                triggerClass="scan-icon-select"
        onChange={(condition) => props.onPatch({ condition })}
      />
    </Show>
  );
}

/** Rarity / finish variant: standard, holo, reverse, stamped, promo, other. */
export function FinishControl(props) {
  const gameId = () => priceGame(props.row, gameIdFromHost());
  const finishes = () => scanFinishOptions(gameId());
  const finish = () => normalizeScanFinish(props.row.foilState, gameId());
  const label = () => finishes().find((f) => f.value === finish())?.label
    || FINISHES.find((f) => f.value === props.row.foilState)?.label
    || props.row.foilState;
  return (
    <Show
      when={!props.closed}
      fallback={(
        <span class="scan-rarity-static">
          <img class="scan-rarity-icon" src={rarityIconSrc(finish() === 'foil' ? 'holo' : finish())} alt="" width="16" height="16" />
          <span>{label()}</span>
        </span>
      )}
    >
      <ScanRarityPicker
        value={finish()}
        game={gameId()}
        finishes={finishes()}
                triggerClass="scan-rarity-select"
        onChange={(foilState) => props.onPatch({ foilState })}
      />
    </Show>
  );
}

/** The three flags a card can carry, as the row's short buttons. */
export function FlagControls(props) {
  const fields = () => {
    const gameId = priceGame(props.row, gameIdFromHost());
    return gameId === 'pokemon' ? FLAG_FIELDS : FLAG_FIELDS.filter((field) => field !== 'firstEdition');
  };
  return (
    <For each={fields()}>
      {(field) => (
        <button
          type="button"
                    disabled={props.closed}
          class={[`flag-${field}`, { on: Boolean(props.row[field]) }]}
          aria-pressed={String(Boolean(props.row[field]))}
          onClick={() => props.onPatch({ [field]: !props.row[field] })}
        >
          {FLAG_SHORT[field]}
        </button>
      )}
    </For>
  );
}

/** The box the card sits in and the slot this batch gave it inside that box. */
export function LocationControl(props) {
  const [open, setOpen] = createSignal(false);
  const [filtering, setFiltering] = createSignal(false);
  const [draft, setDraft] = createSignal(props.row.location ?? '');
  const [active, setActive] = createSignal(0);
  const items = () => boxMenuItems(props.boxes || [], open() && filtering() ? draft() : '', { currentLocation: props.row.location || '' });
  const showMenu = () => {
    if (!open()) return false;
    const list = items();
    if (!list.length) return false;
    if (list.length === 1 && list[0].kind === 'none' && !String(draft() || '').trim() && !String(props.row.location || '').trim()) {
      return false;
    }
    return true;
  };
  const choose = (value) => {
    const next = String(value ?? '');
    setDraft(next);
    setOpen(false);
    if (next !== String(props.row.location ?? '')) {
      props.onPatch({ location: next });
    }
  };
  return (
    <Show
      when={!props.closed}
      fallback={(
        <>
          {props.row.location || 'No location'}
          <b class="loc-slot"><SlotBadge slot={props.slot} fallback={slotText(props.slot)} /></b>
        </>
      )}
    >
      <span class="sd-row-loc-wrap">
        <input
          value={open() ? draft() : (props.row.location ?? '')}
          placeholder="No location"
                    maxlength={64}
          autocomplete="off"
          role="combobox"
          aria-expanded={String(showMenu())}
          onClick={() => {
            setDraft(props.row.location ?? '');
            setFiltering(false);
            setActive(0);
            setOpen(true);
          }}
          onFocus={() => {
            setDraft(props.row.location ?? '');
            setFiltering(false);
            setActive(0);
            setOpen(true);
          }}
          onInput={(e) => {
            setDraft(e.currentTarget.value);
            setFiltering(true);
            setActive(0);
            setOpen(true);
          }}
          onBlur={(e) => {
            setFiltering(false);
            setOpen(false);
            const next = e.currentTarget.value;
            if (next !== String(props.row.location ?? '')) props.onPatch({ location: next });
          }}
          onKeyDown={(e) => {
            if (showMenu()) {
              const list = items();
              if (e.key === 'ArrowDown') {
                // Nothing left after the filter: stepping would latch at -1.
                if (!list.length) return;
                e.preventDefault();
                setActive((i) => Math.max(0, Math.min(list.length - 1, i + 1)));
                return;
              }
              if (e.key === 'ArrowUp') {
                if (!list.length) return;
                e.preventDefault();
                setActive((i) => Math.max(0, i - 1));
                return;
              }
              if (e.key === 'Enter' && list[active()]) {
                e.preventDefault();
                choose(list[active()].value);
                e.currentTarget.blur();
                return;
              }
              if (e.key === 'Escape') {
                // Ending the box edit is the editor's business: the desk's Escape
                // would throw the queue selection away underneath it.
                e.preventDefault();
                e.stopPropagation();
                setFiltering(false);
                setOpen(false);
                return;
              }
            }
            if (e.key === 'Escape') {
              e.preventDefault();
              e.stopPropagation();
              setDraft(props.row.location ?? '');
              e.currentTarget.blur();
              return;
            }
            if (e.key === 'Enter') e.currentTarget.blur();
          }}
        />
        <Show when={showMenu()}>
          <ul class="sd-box-menu sd-row-loc-menu" role="listbox" aria-label="Row location">
            <For each={items()}>
              {(item, i) => (
                <li role="presentation">
                  <button
                    type="button"
                    role="option"
                    aria-selected={String(i() === active())}
                    class={[
                      {
                        on: i() === active(),
                        'sd-box-none': item.kind === 'none',
                        'is-current': item.kind === 'none'
                          ? !String(props.row.location || '').trim()
                          : String(props.row.location || '').trim().toLowerCase() === item.value.toLowerCase(),
                      },
                    ]}
                    onMouseDown={(e) => e.preventDefault()}
                    onMouseEnter={() => setActive(i())}
                    onClick={() => choose(item.value)}
                  >
                    {item.label}
                  </button>
                </li>
              )}
            </For>
          </ul>
        </Show>
      </span>
      <Show when={props.row.location && slotText(props.slot)}>
        <ScanSlotPicker
          row={props.row}
          slot={props.slot}
          label={slotText(props.slot)}
          title={slotTitle(props.slot) ? `${slotTitle(props.slot)} — click to edit` : 'Click to edit stack & position'}
          onApply={(patch) => props.onPatch(patch)}
        />
      </Show>
    </Show>
  );
}

/** How many cards this row stands for. */
export function QuantityControl(props) {
  return (
    <Show when={!props.closed} fallback={props.row.quantity}>
      <input
        inputmode="numeric"
        aria-label={`Quantity for ${props.row.cardName || `row ${props.index + 1}`}`}
        title="Cards in this row (1–99)"
                maxlength={2}
        value={String(props.row.quantity ?? '')}
        onFocus={(e) => e.currentTarget.select()}
        onBlur={(e) => {
          const commit = quantityFieldCommit(props.row, e.currentTarget.value);
          if (commit.action === 'set') props.onPatch({ quantity: commit.quantity });
          else e.currentTarget.value = String(props.row.quantity);
        }}
        onKeyDown={(e) => {
          if (e.key === 'Enter') e.currentTarget.blur();
        }}
      />
    </Show>
  );
}

/** The price box of a row priced when the batch loads. The thin space keeps the
 * italic "d" inside the right-aligned field. */
const ON_LOAD_PLACEHOLDER = 'on load\u2009';
const NO_PRICE_PLACEHOLDER = 'no price\u2009';

/**
 * The price, in the seller's currency. `priceOnLoad`: the row is priced when the
 * batch loads, so an empty field shows it as a ghost until the suggestion lands.
 */
export function PriceControl(props) {
  const row = () => props.row;
  const currency = () => props.priceCurrency || sellerListCurrency();
  // What the seller typed in the price box and has not committed (null: nothing
  // typed). It keeps a patch of the row from repainting the field under them,
  // and it is the desk's only sign that a price was written by hand.
  const [priceTyped, setPriceTyped] = createSignal(null);
  const noMarketPrice = () => !(Number(row().pricePkn) > 0)
    && Boolean(props.priceReason)
    && !(priceTyped() && String(priceTyped()).trim());
  const unpricedOnLoad = () => Boolean(props.priceOnLoad) && !(Number(row().pricePkn) > 0);
  let priceField = null;
  /** Escape restores the box; the blur that follows must then commit nothing. */
  let priceEscaping = false;
  createEffect(
    // `undefined` while the seller types: their text is the value, and nothing
    // the row does may repaint the field under them.
    () => (priceTyped() === null ? priceInputFromPkn(row().pricePkn, currency()) : undefined),
    (text) => {
      if (text === undefined || !priceField || priceField.value === text) return;
      priceField.value = text;
    },
  );
  const calcPreview = () => {
    const raw = priceTyped();
    if (raw == null || !hasPriceExpression(raw)) return null;
    const val = evaluatePriceExpression(raw);
    if (val == null) return { valid: false, label: 'invalid expr' };
    const rounded = Math.round(val * 100) / 100;
    return { valid: true, label: `= ${rounded.toFixed(2).replace(/\.00$/, '')}` };
  };
  return (
    <Show when={!props.closed} fallback={formatSellerPrice(row().pricePkn, currency())}>
      <input
        ref={(el) => { priceField = el; }}
        inputmode="decimal"
        // The price stays in the box while it is being edited: a suggestion
        // is a value, not a button, and it never disappears on focus.
        // With batch pricing an unpriced row is priced when the batch loads,
        // and while its suggestion is in flight the box shows it as a ghost.
        class={{ 'price-on-load': unpricedOnLoad() || noMarketPrice(), 'price-no-market': noMarketPrice() }}
        title={noMarketPrice() ? props.priceReason : 'Type a price or formula (e.g. 7.59 + 10%)'}
        placeholder={noMarketPrice()
          ? NO_PRICE_PLACEHOLDER
          : unpricedOnLoad()
            ? ON_LOAD_PLACEHOLDER
            : row().pricePkn != null ? priceInputFromPkn(row().pricePkn, currency()) : currency()}
        onFocus={(e) => e.currentTarget.select()}
        onInput={(e) => {
          // The first keystroke is the seller taking over this shape's price;
          // clicking into the box is not.
          if (priceTyped() === null) props.onPriceEdited?.(row().id);
          setPriceTyped(e.currentTarget.value);
        }}
        onBlur={(e) => {
          if (priceEscaping) {
            priceEscaping = false;
            setPriceTyped(null);
            return;
          }
          const r = row();
          const commit = priceFieldBlur(r, e.currentTarget.value, currency(), priceTyped() !== null);
          setPriceTyped(null);
          if (commit.action === 'set') {
            props.onPatch({ pricePkn: commit.pricePkn, ...(r.priceSuggested ? { priceSuggested: false } : {}) });
            return;
          }
          // Invalid text left in the price field of an unpriced or suggested row gives the
          // price back to the default; `priceTyped` re-paints the field either way.
          if (commit.action === 'default' || (commit.action === 'restore' && (r.pricePkn == null || r.priceSuggested))) props.onPriceEmptied?.(r);
        }}
        onKeyDown={(e) => {
          if (e.key === 'Enter') e.currentTarget.blur();
          if (e.key === 'Escape') {
            // The price goes back to what the row holds and the box closes without a
            // write; the queue keeps its selection and its staged bulk edits (P0-WEB-3).
            e.preventDefault();
            e.stopPropagation();
            priceEscaping = true;
            e.currentTarget.value = priceInputFromPkn(row().pricePkn, currency());
            e.currentTarget.blur();
          }
        }}
      />
      <Show when={calcPreview()}>
        {(preview) => (
          <span class={['c-price-calc-preview', { 'is-invalid': !preview().valid }]} aria-live="polite">
            {preview().label}
          </span>
        )}
      </Show>
    </Show>
  );
}

/**
 * The pricing the row is priced with, opening the pricer pop-up for it.
 * `reason`: why that pricing left the row without a price, added to its title.
 */
export function PricingChip(props) {
  // Why the pricing this row named left it without one, when it did.
  const chipNote = (base) => (props.reason ? `${base}. ${props.reason}` : base);
  return (
    <Show when={props.chip}>
      {(chip) => (chip().kind === 'batch' ? (
        // The batch default is not this row's choice, so it is the price
        // shown and nothing to click: tick the row and use "Price
        // selected" to price this row differently.
        <span
          class={['c-pricing-chip', 'is-batch']}
          style={{ cursor: 'default' }}
          title={chipNote('Batch default · tick the row and use Price selected to change it for this row')}
        >
          {chip().label}
        </span>
      ) : (
        <button
          type="button"
          class={['c-pricing-chip', `is-${chip().kind}`]}
                    disabled={props.closed}
          title={chipNote(chip().kind === 'own' ? 'This row’s own pricing · change it' : 'No pricing for this row · change it')}
          aria-label={`Pricing: ${chip().label}. Change it for this row`}
          onClick={(event) => {
            event.stopPropagation();
            props.onClick?.();
          }}
        >
          {chip().label}
        </button>
      ))}
    </Show>
  );
}

/**
 * One click to the market a row's price came from, so the number can be checked
 * against the listing it was read from (`scan-desk/market-link.js`).
 */
export function MarketLink(props) {
  return (
    <Show when={props.marketRef}>
      {(ref) => (
        <button
          type="button"
          class={`c-market-link is-${ref().source}`}
                    disabled={props.closed}
          title={ref().title}
          aria-label={ref().title}
          onClick={(event) => {
            event.stopPropagation();
            props.onOpen?.();
          }}
        >
          {ref().label}
          <span class="c-market-link-out" aria-hidden="true">↗</span>
        </button>
      )}
    </Show>
  );
}

/** Take this card out of the batch (undoable). */
export function RemoveButton(props) {
  return (
    <Show when={!props.closed}>
      <button
        type="button"
        class="scan-remove"
                title="Remove (Backspace)"
        aria-label={`Remove ${props.row.cardName || 'card'}`}
        onClick={(event) => {
          event.stopPropagation();
          props.onRemove?.();
        }}
      >
        ×
      </button>
    </Show>
  );
}

/**
 * One queue row. `row` is the live row; `priceOnLoad`: the row is priced when
 * the batch loads (its own pricing choice, else the batch's). `picked` /
 * `onTogglePick`: the row's checkbox (rows to price together);
 * `pricingChip` (`{ label, kind }`) / `onPricingChip`: the row's pricing
 * choice under the price, opening the pricer pop-up for this row.
 * `priceReason`: why that choice left this row without a price, said under it.
 * `marketRef` (`{ label, title }`) / `onOpenMarket`: the row's reference market,
 * one click away next to the pricing chip.
 */
export function QueueRow(props) {
  const row = () => props.row;
  const state = () => recognitionState(row(), { problem: props.problem, hidePrice: props.hidePrice });

  return (
    <div
      class={['scan-row', { focused: props.focused, selected: props.selected, picked: props.picked, done: row().status === 'submitted' }]}
      role="row"
      aria-selected={String(Boolean(props.focused || props.selected))}
      data-row={row().id}
      data-morph-card="true"
      onMouseDown={(event) => {
        if (event.target.closest('input,select,button,textarea')) return;
        props.onFocus(event);
      }}
    >
      <span class="c-num">
        <PickBox row={row()} index={props.index} picked={props.picked} onTogglePick={props.onTogglePick} />
      </span>
      <span class="c-identity">
        <CardThumb row={row()} image={props.image} closed={props.closed} />
        <CardIdentity
          row={row()}
          closed={props.closed}
          replacing={props.replacing}
          preferredLanguage={props.preferredLanguage}
          remapTried={props.remapTried}
          onPick={(id) => props.onPick(id)}
          onReplaceDone={() => props.onReplaceDone()}
          onOpenMarketSource={props.onOpenMarketSource}
        />
      </span>
      <span class="c-lang">
        <LanguageControl row={row()} closed={props.closed} onPatch={props.onPatch} />
      </span>
      <span class="c-cond">
        <ConditionControl row={row()} closed={props.closed} onPatch={props.onPatch} />
      </span>
      <span class="c-finish">
        <FinishControl row={row()} closed={props.closed} onPatch={props.onPatch} />
      </span>
      <span class="c-flags">
        <FlagControls row={row()} closed={props.closed} onPatch={props.onPatch} />
      </span>
      <span class="c-loc" title={slotTitle(props.slot)}>
        <LocationControl row={row()} slot={props.slot} boxes={props.boxes} closed={props.closed} onPatch={props.onPatch} />
      </span>
      <span class="c-qty">
        <QuantityControl row={row()} index={props.index} closed={props.closed} onPatch={props.onPatch} />
      </span>
      <Show when={!props.hidePrice}>
        <span class={['c-price', { suggested: row().priceSuggested }]}>
          <PriceControl
            row={row()}
            closed={props.closed}
            priceCurrency={props.priceCurrency}
            priceOnLoad={props.priceOnLoad}
            priceReason={props.priceReason}
            onPatch={props.onPatch}
            onPriceEdited={props.onPriceEdited}
            onPriceEmptied={props.onPriceEmptied}
          />
          <Show when={props.pricingChip || props.priceFallback}>
            <span class="c-price-tools">
              <Show when={props.pricingChip}>
                <PricingChip
                  chip={props.pricingChip}
                  reason={props.priceReason}
                  closed={props.closed}
                  onClick={props.onPricingChip}
                />
              </Show>
              <Show when={props.priceFallback}>
                <PriceFallbackAlert
                  fallback={props.priceFallback}
                  priceCurrency={props.priceCurrency}
                  disabled={props.closed}
                  onPickFallback={props.onPickFallback}
                />
              </Show>
            </span>
          </Show>
          <Show when={props.priceReason}>
            <small class="c-price-reason" title={props.priceReason}>{props.priceReason}</small>
          </Show>
        </span>
      </Show>
      <span class="c-remove">
        <RowPhotoButton
          row={row()}
          closed={props.closed}
          onClick={() => props.onOpenPhotos?.()}
        />
        <RowCommentButton
          row={row()}
          closed={props.closed}
          onClick={() => props.onOpenComment?.()}
        />
        <RemoveButton row={row()} closed={props.closed} onRemove={props.onRemove} />
      </span>
    </div>
  );
}

let suggestListSeq = 0;

/** The listbox id one suggest input points `aria-controls` / `-activedescendant` at. */
function nextSuggestListId(prefix) {
  suggestListSeq += 1;
  return `scan-${prefix}-suggest-${suggestListSeq}`;
}

function PrintingSuggestList(props) {
  return (
    <Show when={props.results.length}>
      <span class="scan-replace-list" role="listbox" id={props.listId}>
        <For each={props.results}>
          {(card, i) => {
            const hero = () => suggestHeroSrc(card);
            const names = suggestNameLines(card);
            const meta = suggestMetaParts(card, ' ');
            return (
              <ThumbZoom
                src={hero()}
                full={Boolean(hero())}
                alt={card.name || ''}
                allowNarrow
                delayMs={50}
                maxHeight={520}
              >
                <button
                  type="button"
                  role="option"
                  id={`${props.listId}-opt-${i()}`}
                  aria-selected={String(i() === props.active)}
                  class={i() === props.active ? 'on' : ''}
                  onMouseDown={(e) => {
                    e.preventDefault();
                    props.onPick(card.id);
                  }}
                >
                  <Show when={card.image}><img class="scan-replace-thumb" src={card.image} alt="" /></Show>
                  <span class="scan-replace-name">
                    <span class="scan-replace-title">{names.title}</span>
                    <Show when={names.sub}><span class="scan-replace-sub">{names.sub}</span></Show>
                  </span>
                  <em class="scan-replace-meta">
                    <span class="scan-replace-meta-text">
                      <span class="scan-replace-before">{meta.before}</span>
                      <Show when={meta.number}><b class="scan-replace-num">{meta.number}</b></Show>
                      <Show when={meta.after}><span class="scan-replace-after">{meta.after}</span></Show>
                    </span>
                    <Show when={card.set}>
                      <span class="scan-replace-set-icon" aria-hidden="true">
                        <ExpansionMark
                          setName={card.set}
                          number={card.number}
                          cardId={card.id}
                          symbolUrl={card.symbolUrl}
                        />
                      </span>
                    </Show>
                  </em>
                </button>
              </ThumbZoom>
            );
          }}
        </For>
      </span>
    </Show>
  );
}

function suggestKeyDown(e, { results, active, setActive, onPick, onEscape }) {
  if (e.key === 'ArrowDown') {
    // An empty list has nowhere to walk, and stepping it latched the cursor at -1,
    // where it stayed until the next results arrived. (P1-WEB-10)
    if (!results.length) return;
    e.preventDefault();
    setActive((i) => Math.max(0, Math.min(results.length - 1, i + 1)));
  } else if (e.key === 'ArrowUp') {
    if (!results.length) return;
    e.preventDefault();
    setActive((i) => Math.max(0, i - 1));
  } else if (e.key === 'Enter' && results[active]) {
    e.preventDefault();
    onPick(results[active].id);
  } else if (e.key === 'Escape') {
    e.preventDefault();
    onEscape?.();
  }
}

/** Header typeahead engine (liveSuggestGroups + fetchSuggestRanked). */
function createScanPrintingSuggest(query, { game: gameSource = null } = {}) {
  const results = createLiveSuggest(query, { kind: 'singles', limit: 20, game: gameSource });
  const [active, setActive] = createSignal(0);
  createEffect(query, () => { setActive(0); }, { defer: true });
  createEffect(results, (list) => {
    setActive((i) => (list.length ? Math.min(i, list.length - 1) : 0));
  });
  return { results, active, setActive };
}

function DraftHotkeyLegend(props) {
  const groups = [
    ['Condition', DRAFT_HOTKEY_LEGEND.condition],
    ['Language', DRAFT_HOTKEY_LEGEND.language],
    ['Flags', DRAFT_HOTKEY_LEGEND.toggles],
    ['Actions', DRAFT_HOTKEY_LEGEND.actions],
  ];
  return (
    <div class="scan-hotkey-legend" data-testid="hotkey-legend">
      <p class="scan-hotkey-legend-title">
        Use your keyboard or click a key to edit this card
      </p>
      <For each={groups}>
        {([title, entries]) => (
          <div class="scan-hotkey-row" role="group" aria-label={title}>
            <span class="scan-hotkey-row-label">{title}</span>
            <span class="scan-hotkey-chips">
              <For each={entries}>
                {(entry) => {
                  const active = () => draftLegendActive(entry, props.draft);
                  return (
                    <button
                      type="button"
                      class={['scan-hotkey-chip', { on: active() }]}
                      aria-pressed={String(Boolean(active()))}
                      title={`${entry.key} → ${entry.label}`}
                      onMouseDown={(event) => {
                        // Keep Qty focused (PT legend does the same).
                        event.preventDefault();
                        dispatchDraftHotkey(props.qtyInput(), entry);
                      }}
                    >
                      <kbd>{entry.key}</kbd>
                      <span>{entry.label}</span>
                    </button>
                  );
                }}
              </For>
            </span>
          </div>
        )}
      </For>
    </div>
  );
}

/**
 * Add card by name (header typeahead), then the PowerTools single-card draft:
 * Qty focused, hotkeys edit, Enter creates. `qtyRef` / `searchRef` receive the
 * Qty and search inputs; `qtyInput` reads the current Qty input.
 */
export function ManualAddBar(props) {
  const [query, setQuery] = createSignal('');
  const [addGame, setAddGame] = createSignal(game().id);
  const listId = nextSuggestListId('add');
  createEffect(() => game().id, (next) => {
    setAddGame(next);
  }, { defer: true });
  const { results, active, setActive } = createScanPrintingSuggest(() => (props.draft ? '' : query()), { game: addGame });
  const pick = (cardId) => {
    const found = results().find((row) => row.id === cardId) || { id: cardId };
    props.onPickCard({ ...found, game: found.game || addGame() });
    setQuery('');
    setActive(0);
  };
  const draft = () => props.draft;
  const finishLabel = () => {
    const gameId = draft().game || gameIdFromHost();
    const finish = normalizeScanFinish(draft().foilState, gameId);
    return scanFinishOptions(gameId).find((f) => f.value === finish)?.label || draft().foilState;
  };
  const flags = () => [
    draft().firstEdition ? '1st' : null,
    draft().signed ? 'Signed' : null,
    draft().altered ? 'Altered' : null,
  ].filter(Boolean).join(' · ');
  const searchPlaceholder = () => (
    addGame() === 'pokemon'
      ? 'Same as header search — name, set, number…'
      : `Search ${GAMES[addGame()]?.name || addGame()} cards — name, set, number…`
  );

  return (
    <Show
      when={draft()}
      fallback={(
        <section class="scan-manual-add" aria-label="Add card by name">
          <span class="scan-manual-add-label">Add card</span>
          <select
            class="scan-manual-game"
            aria-label="TCG for adding cards"
            value={addGame()}
            onChange={(e) => {
              setAddGame(e.currentTarget.value);
              setActive(0);
            }}
          >
            <For each={SCAN_GAMES}>
              {(entry) => <option value={entry.id}>{entry.name}</option>}
            </For>
          </select>
          <div class="scan-manual-add-field">
            <div class="scan-manual-add-box">
              <div class="scan-manual-add-lang">
                <LangToggle noNavigate />
              </div>
              <input
                ref={(el) => props.searchRef?.(el)}
                value={query()}
                placeholder={searchPlaceholder()}
                aria-label="Search to add a card"
                autocomplete="off"
                role="combobox"
                aria-autocomplete="list"
                aria-expanded={String(results().length > 0)}
                aria-controls={results().length ? listId : undefined}
                aria-activedescendant={results().length ? `${listId}-opt-${active()}` : undefined}
                onInput={(e) => setQuery(e.currentTarget.value)}
                onKeyDown={(e) => suggestKeyDown(e, {
                  results: results(),
                  active: active(),
                  setActive,
                  onPick: pick,
                  onEscape: () => {
                    if (query()) {
                      e.stopPropagation();
                      setQuery('');
                    } else {
                      e.currentTarget.blur();
                    }
                  },
                })}
              />
              {/* The desk's Pokémon pool, so the Pokémon chip — even when the
                  visitor is scanning from another TCG's site. */}
              <Show when={addGame() === 'pokemon'}><PrintLangToggle gameId="pokemon" /></Show>
            </div>
            <PrintingSuggestList listId={listId} results={results()} active={active()} onPick={pick} />
          </div>
        </section>
      )}
    >
      <section class="scan-manual-add is-draft" aria-label="Article being added" data-testid="article-being-added">
        <span class="scan-manual-add-label">Adding</span>
        <div class="scan-draft-card">
          <Show when={draft().image} fallback={<span class="art-empty" />}>
            <ThumbZoom
              src={suggestHeroSrc(draft())}
              full={Boolean(suggestHeroSrc(draft()))}
              alt={draft().name || ''}
              allowNarrow
              delayMs={50}
              maxHeight={520}
            >
              <img src={draft().image} alt="" />
            </ThumbZoom>
          </Show>
          <div class="scan-draft-copy">
            <span class="scan-draft-head">
              <strong>{draft().name || `#${draft().cardId}`}</strong>
              <Show when={draft().game && draft().game !== 'pokemon'}>
                <span class="scan-game-badge">{GAMES[draft().game]?.name || draft().game}</span>
              </Show>
            </span>
            <em class="scan-draft-meta">
              <Show when={draft().set}>
                <span class="scan-replace-set-icon" aria-hidden="true">
                  <ExpansionMark
                    setName={draft().set}
                    number={draft().number}
                    cardId={draft().cardId}
                    symbolUrl={draft().symbolUrl}
                  />
                </span>
              </Show>
              <span>{[draft().set, draft().number].filter(Boolean).join(' · ')}</span>
            </em>
          </div>
        </div>
        <label class="scan-draft-qty">
          <span>Qty</span>
          <input
            ref={(el) => props.qtyRef?.(el)}
            data-pokoin-hotkeys="qty"
            data-testid="quanty-input-add-new-article"
            inputmode="numeric"
            autocomplete="off"
            value={draft().quantity === '' || draft().quantity == null ? '' : String(draft().quantity)}
            onInput={(e) => {
              const raw = e.currentTarget.value.replace(/\D/g, '').slice(0, 2);
              // Controlled like React: a rejected character is dropped from the field.
              e.currentTarget.value = raw;
              props.onDraftChange({ ...draft(), quantity: raw === '' ? '' : Number(raw) });
            }}
            onFocus={(e) => e.currentTarget.select()}
          />
        </label>
        <div class="scan-draft-attrs" aria-live="polite">
          <span class="scan-draft-attr-chip">
            <img class="scan-cond-chip" src={conditionChipSrc(draft().condition)} alt="" width="24" height="17" />
            {draft().condition}
          </span>
          <span class="scan-draft-attr-chip">
            <img class="scan-lang-flag" src={flagSrc(draft().language)} alt="" width="16" height="16" />
            {draft().language}
          </span>
          <span class="scan-draft-attr-chip">
            <img class="scan-rarity-icon" src={rarityIconSrc(draft().foilState)} alt="" width="16" height="16" />
            {finishLabel()}
          </span>
          <Show when={flags()}><span>{flags()}</span></Show>
          <Show when={draft().location}><span>{draft().location}</span></Show>
        </div>
        <div class="scan-draft-actions">
          <button type="button" class="btn ghost" onClick={() => props.onCancelDraft()}>Cancel</button>
          <button type="button" class="btn ghost" onClick={() => props.onCreateCopy()} title="c">Create &amp; copy</button>
          <button type="button" class="btn" onClick={() => props.onCreate()} title="Enter">Create</button>
        </div>
        <DraftHotkeyLegend draft={draft()} qtyInput={props.qtyInput} />
      </section>
    </Show>
  );
}

function ReplacePrinting(props) {
  const [query, setQuery] = createSignal(untrack(() => props.seed || ''));
  const [replaceGame, setReplaceGame] = createSignal(untrack(() => props.game || game().id));
  const listId = nextSuggestListId('replace');
  let input;
  const { results, active, setActive } = createScanPrintingSuggest(query, { game: replaceGame });
  const pickHit = (id) => {
    const hit = results().find((row) => String(row.id) === String(id)) || null;
    props.onPick(id, hit ? { ...hit, game: hit.game || replaceGame() } : { id, game: replaceGame() });
  };
  onSettled(() => {
    input?.focus();
    input?.select();
  });
  return (
    <span class={props.inline ? 'scan-replace inline' : 'scan-replace'} role="dialog" aria-label="Replace printing">
      <span class="scan-replace-row">
        <select
          class="scan-manual-game is-compact"
          aria-label="TCG for replacement search"
          value={replaceGame()}
          onChange={(e) => {
            setReplaceGame(e.currentTarget.value);
            setActive(0);
          }}
        >
          <For each={SCAN_GAMES}>
            {(entry) => <option value={entry.id}>{entry.name}</option>}
          </For>
        </select>
        <input
          ref={(el) => { input = el; }}
          value={query()}
          placeholder={replaceGame() === 'pokemon' ? 'Same as header search — name, set, number…' : `Search ${GAMES[replaceGame()]?.name || replaceGame()} cards…`}
          aria-label="Replace printing search"
          role="combobox"
          aria-autocomplete="list"
          aria-expanded={String(results().length > 0)}
          aria-controls={results().length ? listId : undefined}
          aria-activedescendant={results().length ? `${listId}-opt-${active()}` : undefined}
          onInput={(e) => setQuery(e.currentTarget.value)}
          onKeyDown={(e) => suggestKeyDown(e, {
            results: results(),
            active: active(),
            setActive,
            onPick: pickHit,
            onEscape: () => {
              // Closing the picker is this search's business; the desk must not also
              // run its cancel underneath (P0-WEB-3).
              e.stopPropagation();
              props.onClose();
            },
          })}
        />
      </span>
      <PrintingSuggestList
        listId={listId}
        results={results()}
        active={active()}
        onPick={pickHit}
      />
    </span>
  );
}


/** Right-side camera button: opens the up-to-2 photos modal for this row. */
export function RowPhotoButton(props) {
  const count = () => (Array.isArray(props.row?.photoUrls) ? props.row.photoUrls.length : 0);
  const title = () => (
    count() > 0
      ? `${count()}/${MAX_LISTING_PHOTOS} ${count() === 1 ? 'photo' : 'photos'} attached — click to edit (synced to Pokoin & CardTrader)`
      : 'Add up to 2 photos (synced to Pokoin & CardTrader)'
  );
  return (
    <button
      type="button"
      class={['scan-row-action', 'is-photo', { 'has-data': count() > 0 }]}
      tabindex={-1}
      disabled={props.closed}
      title={title()}
      aria-label={title()}
      onClick={(event) => {
        event.stopPropagation();
        props.onClick?.();
      }}
    >
      <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="M23 19a2 2 0 0 1-2 2H3a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h4l2-3h6l2 3h4a2 2 0 0 1 2 2z" />
        <circle cx="12" cy="13" r="4" />
      </svg>
      <Show when={count() > 0}>
        <span class="scan-row-action-badge">{count()}</span>
      </Show>
    </button>
  );
}

/** Right-side comment button: opens the listing comment modal for this row. */
export function RowCommentButton(props) {
  const text = () => String(props.row?.sellerComment || '').trim();
  const hasComment = () => text().length > 0;
  const title = () => (
    hasComment()
      ? `Comment: ${text()} — click to edit`
      : 'Add listing comment (synced to Pokoin & CardTrader)'
  );
  return (
    <button
      type="button"
      class={['scan-row-action', 'is-comment', { 'has-data': hasComment() }]}
      tabindex={-1}
      disabled={props.closed}
      title={title()}
      aria-label={title()}
      onClick={(event) => {
        event.stopPropagation();
        props.onClick?.();
      }}
    >
      <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" />
      </svg>
      <Show when={hasComment()}>
        <span class="scan-row-action-dot" aria-hidden="true" />
      </Show>
    </button>
  );
}

/** Compact modal for adding/removing up to 2 listing photos on a scan row. */
export function RowPhotosModal(props) {
  let modalEl;
  let fileInputEl;
  const [uploading, setUploading] = createSignal(false);
  const [uploadError, setUploadError] = createSignal('');
  const [dragOver, setDragOver] = createSignal(false);
  const photos = () => (Array.isArray(props.row?.photoUrls) ? props.row.photoUrls.slice(0, MAX_LISTING_PHOTOS) : []);

  useDialogFocusTrap(() => Boolean(props.row), () => modalEl, () => props.onClose?.());

  async function addFiles(fileList) {
    const files = [...(fileList || [])].filter((f) => f && f.type && f.type.startsWith('image/'));
    const current = photos();
    const room = MAX_LISTING_PHOTOS - current.length;
    if (!files.length || room <= 0 || uploading()) return;
    setUploading(true);
    setUploadError('');
    try {
      const added = [];
      if (props.preview) {
        for (const file of files.slice(0, room)) {
          const dataUrl = await photoFileToJpeg(file);
          added.push(dataUrl);
        }
      } else {
        const token = await getBearer();
        for (const file of files.slice(0, room)) {
          const dataUrl = await photoFileToJpeg(file);
          const saved = await uploadChatPhoto(token, dataUrl, 'listing');
          if (saved?.url) added.push(saved.url);
        }
      }
      if (added.length) {
        const next = [...current, ...added].slice(0, MAX_LISTING_PHOTOS);
        await props.onSave?.(next);
      }
    } catch (err) {
      setUploadError(err?.message || 'Could not upload photo.');
    } finally {
      setUploading(false);
    }
  }

  function removeAt(index) {
    if (uploading()) return;
    const next = photos().filter((_, i) => i !== index);
    props.onSave?.(next);
  }

  return (
    <div
      class="scan-modal"
      role="dialog"
      aria-modal="true"
      aria-label="Listing photos"
      ref={(el) => { modalEl = el; }}
      onClick={(event) => { if (event.target === event.currentTarget) props.onClose?.(); }}
      onPaste={(event) => {
        const items = [...(event.clipboardData?.files || [])];
        if (items.length) addFiles(items);
      }}
    >
      <div class="scan-modal-box scan-extras-modal">
        <div class="scan-extras-head">
          <div>
            <h2>Listing photos</h2>
            <p class="scan-extras-sub">
              {props.row?.cardName || 'Card'}
              <Show when={props.row?.setName}> · {props.row.setName}</Show>
            </p>
          </div>
          <span class="scan-extras-pill">{photos().length}/{MAX_LISTING_PHOTOS}</span>
        </div>

        <input
          ref={(el) => { fileInputEl = el; }}
          type="file"
          accept="image/*"
          multiple
          hidden
          onChange={(event) => {
            addFiles(event.currentTarget.files);
            event.currentTarget.value = '';
          }}
        />

        <div
          class={['scan-photo-slots', { 'is-drag': dragOver() }]}
          onDragOver={(e) => { e.preventDefault(); setDragOver(true); }}
          onDragLeave={() => setDragOver(false)}
          onDrop={(e) => {
            e.preventDefault();
            setDragOver(false);
            addFiles(e.dataTransfer?.files);
          }}
        >
          {[0, 1].map((idx) => {
            const url = () => photos()[idx] || '';
            const slotLabel = idx === 0 ? 'Photo 1 · Front' : 'Photo 2 · Back';
            return (
              <Show
                when={url()}
                fallback={(
                  <button
                    type="button"
                    class="scan-photo-slot is-empty"
                    disabled={uploading() || photos().length >= MAX_LISTING_PHOTOS}
                    onClick={() => fileInputEl?.click()}
                  >
                    <svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true">
                      <path d="M12 5v14M5 12h14" stroke-linecap="round" />
                    </svg>
                    <span>{uploading() ? 'Uploading…' : slotLabel}</span>
                  </button>
                )}
              >
                <div class="scan-photo-slot is-filled">
                  <img src={url()} alt={slotLabel} />
                  <span class="scan-photo-slot-tag">{idx === 0 ? 'Front' : 'Back'}</span>
                  <button
                    type="button"
                    class="scan-photo-slot-remove"
                    title="Remove photo"
                    aria-label={`Remove ${slotLabel}`}
                    disabled={uploading()}
                    onClick={() => removeAt(idx)}
                  >
                    ×
                  </button>
                </div>
              </Show>
            );
          })}
        </div>

        <Show when={uploadError()}>
          <p class="scan-extras-err" role="alert">{uploadError()}</p>
        </Show>

        <p class="scan-extras-hint">
          Click a slot, drop, or paste (Ctrl+V). Synced to Pokoin &amp; CardTrader (both sides combined on CardTrader).
        </p>

        <div class="scan-modal-actions">
          <Show when={photos().length < MAX_LISTING_PHOTOS}>
            <button type="button" class="btn ghost" disabled={uploading()} onClick={() => fileInputEl?.click()}>
              {uploading() ? 'Uploading…' : 'Upload photo'}
            </button>
          </Show>
          <button type="button" class="btn" disabled={uploading()} onClick={() => props.onClose?.()}>
            Done
          </button>
        </div>
      </div>
    </div>
  );
}

/** Compact modal for editing the listing comment on a scan row. */
export function RowCommentModal(props) {
  let modalEl;
  let textareaEl;
  const [draft, setDraft] = createSignal(untrack(() => String(props.row?.sellerComment || '')));

  useDialogFocusTrap(() => Boolean(props.row), () => modalEl, () => props.onClose?.());
  onSettled(() => {
    textareaEl?.focus();
    const len = textareaEl?.value?.length || 0;
    textareaEl?.setSelectionRange?.(len, len);
  });

  function commit() {
    props.onSave?.(draft().trim());
    props.onClose?.();
  }

  return (
    <div
      class="scan-modal"
      role="dialog"
      aria-modal="true"
      aria-label="Listing comment"
      ref={(el) => { modalEl = el; }}
      onClick={(event) => { if (event.target === event.currentTarget) props.onClose?.(); }}
    >
      <div class="scan-modal-box scan-extras-modal">
        <div class="scan-extras-head">
          <div>
            <h2>Listing comment</h2>
            <p class="scan-extras-sub">
              {props.row?.cardName || 'Card'}
              <Show when={props.row?.setName}> · {props.row.setName}</Show>
            </p>
          </div>
          <span class="scan-extras-pill">{draft().length}/500</span>
        </div>

        <textarea
          ref={(el) => { textareaEl = el; }}
          class="scan-comment-textarea"
          rows={4}
          maxLength={500}
          placeholder="e.g. Tiny whitening on top-left back corner, clean holo surface…"
          value={draft()}
          onInput={(event) => setDraft(event.currentTarget.value)}
          onKeyDown={(event) => {
            if ((event.metaKey || event.ctrlKey) && event.key === 'Enter') {
              event.preventDefault();
              commit();
            }
          }}
        />

        <p class="scan-extras-hint">
          Shown on the Pokoin listing and synced as the CardTrader description.
        </p>

        <div class="scan-modal-actions">
          <Show when={draft().trim().length > 0}>
            <button
              type="button"
              class="btn ghost"
              onClick={() => {
                setDraft('');
                props.onSave?.('');
                props.onClose?.();
              }}
            >
              Clear
            </button>
          </Show>
          <button type="button" class="btn ghost" onClick={() => props.onClose?.()}>
            Cancel (Esc)
          </button>
          <button type="button" class="btn" onClick={commit}>
            Save
          </button>
        </div>
      </div>
    </div>
  );
}
