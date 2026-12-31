import { For, Show } from 'solid-js';
import { inventoryListingHref } from '@market/inventory-listings.js';
import { conditionChipSrc, conditionShort, conditionTone, listingLanguageFlag } from '@market/listing-meta.js';
import {
  alsoInLabels,
  lineIsFoil,
  lineIsReverse,
  lineKeyOf,
  lineLocation,
  lineLocationFromPt,
  lineQuantity,
  lineTextFacets,
  pickChoices,
} from '@market/zero-pick.js';
import ScanImage from '../ScanImage.jsx';
import { CommentIcon, FoilMark, IssueBadge, lineImage, linePrice, lineWhere, PickChoiceButtons, PtPlace, ReverseMark } from './zero-bits.jsx';
import { CheckIcon, FlagIcon, PinIcon } from './zero-icons.jsx';

/** Foil / 1st ed. / signed / altered / graded (condition, language and reverse have their own marks). */
const textFacets = (line) => lineTextFacets({ ...line, condition: '', language: '' });

/** Condition chip, language flag, reverse, foil, other facets and the Power Tools place. */
function CardMarks(props) {
  const flag = () => (props.item.language ? listingLanguageFlag(props.item.language) : null);
  return (
    <span class="zb-marks">
      <Show when={props.item.condition}>
        <img
          class={['zb-cond', `is-${conditionTone(props.item.condition)}`]}
          src={conditionChipSrc(props.item.condition)}
          alt={conditionShort(props.item.condition)}
          title={props.item.condition}
          width="29"
          height="20"
        />
      </Show>
      <Show when={flag()}>
        {(lang) => <img class="inv-flag" src={lang().src} alt={lang().label} title={lang().label} width="19" height="19" />}
      </Show>
      <Show when={lineIsReverse(props.item)}><ReverseMark /></Show>
      <Show when={lineIsFoil(props.item)}><FoilMark item={props.item} /></Show>
      <For each={textFacets(props.item)}>{(facet) => <span class="zero-facet">{facet}</span>}</For>
      <PtPlace item={props.item} />
      <Show when={props.price && linePrice(props.item)}><span class="zb-price">{linePrice(props.item)}</span></Show>
      <Show when={String(props.item.comment || '').trim()}>{(text) => <CommentIcon text={text()} />}</Show>
    </span>
  );
}

/** The round pick button: empty while open, green with a tick once picked. */
function PickRing(props) {
  return (
    <button
      type="button"
      class="zb-ring"
      disabled={props.off}
      title={props.title}
      aria-label={props.label}
      aria-pressed={props.done ? 'true' : 'false'}
      aria-busy={props.busy ? 'true' : undefined}
      onClick={props.onToggle}
    >
      <span class={['zb-ring-dot', { 'is-on': props.done, 'is-busy': props.busy }]}>
        <Show when={props.done}><CheckIcon size={props.small ? 19 : 22} /></Show>
      </span>
    </button>
  );
}

/**
 * One card of a box: a row (`layout="list"`) or a tile (`layout="grid"`).
 * `position` is its place inside the box; in one flat list it is the whole
 * location. Every way to act on the line comes from the shipment panel.
 */
export default function BoxCard(props) {
  const item = () => props.item;
  const grid = () => props.layout === 'grid';
  const name = () => item().name || 'Card';
  const quantity = () => lineQuantity(item());
  const pick = () => props.pick || { picked: 0, issue: null };
  const done = () => Boolean(props.done);
  const chooser = () => pickChoices(item(), { enabled: !done() });
  const taken = () => Boolean(item().ownTaken) && !done();
  const off = () => props.busy || taken();
  const also = () => alsoInLabels(item());
  const place = () => String(props.position || '').trim() || (lineLocation(item()) ? '' : 'No box');
  const title = () => {
    if (done()) return 'Put this card back';
    if (!taken()) return `Pick from ${chooser().ownBox.label || lineLocation(item()) || 'your stock'}`;
    return chooser().notice || "That box's copy was already picked for another line; choose another box below";
  };
  const toggle = () => (done() ? props.onUndo(item()) : props.onPick(item()));
  const split = () => Number(item().itemQuantity) > quantity();
  const ring = (small) => (
    <PickRing
      small={small}
      done={done()}
      busy={props.busy}
      off={off()}
      title={title()}
      label={`${done() ? 'Put back' : 'Pick'} ${name()}`}
      onToggle={toggle}
    />
  );
  const placeText = () => (
    <Show when={place()}>
      <span
        class={['zb-pos', { 'is-none': !lineLocation(item()) }]}
        title={lineLocationFromPt(item()) ? 'Location from Power Tools' : undefined}
      >
        {place()}
      </span>
    </Show>
  );
  const nameText = () => (
    <span class="zb-name" title={item().nameEn ? `${name()} (${item().nameEn})` : name()}>
      <Show when={item().cardId} fallback={name()}>
        <a href={inventoryListingHref(item())}>{name()}</a>
      </Show>
      <Show when={item().nameEn}><small> {item().nameEn}</small></Show>
    </span>
  );
  const alsoText = () => (
    <Show when={also().length && !done() && !taken()}>
      <Show
        when={chooser().offers.length}
        fallback={<span class="zb-also" title="Also in these boxes"><PinIcon size={14} />{also().join(', ')}</span>}
      >
        <button type="button" class="zb-also" title="Pick it from another box" disabled={props.busy} onClick={() => props.onSwap(item())}>
          <PinIcon size={14} />{also().join(', ')}
        </button>
      </Show>
    </Show>
  );
  const flagButton = () => (
    <button
      type="button"
      class={['zb-flag', { 'is-on': Boolean(pick().issue) }]}
      aria-label={pick().issue ? `Edit the problem with ${name()}` : `Report a problem with ${name()}`}
      title={pick().issue ? 'Edit problem' : 'Report a problem'}
      onClick={() => props.onIssue(item())}
    >
      <FlagIcon size={18} />
    </button>
  );
  const count = () => `${pick().picked}/${quantity()}`;
  /** What only some cards have: other boxes, a problem, what the last click did. */
  const extra = () => (
    <div class="zb-extra">
      <Show when={props.pickedFrom}><span class="zb-note">{props.pickedFrom}</span></Show>
      <Show when={pick().issue}>
        <span class="zb-issue">
          <IssueBadge issue={pick().issue} />
          <button type="button" class="zb-link" onClick={() => props.onClearIssue(item())}>Clear</button>
        </span>
      </Show>
      <Show when={chooser().notice}><span class="zb-warn" role="status">{chooser().notice}</span></Show>
      <PickChoiceButtons
        item={item()}
        chooser={chooser()}
        done={done()}
        busy={props.busy}
        issue={pick().issue}
        swapLink={!also().length}
        hideChoices={also().length > 0 && !taken()}
        onPick={props.onPick}
        onSwap={props.onSwap}
        onUnavailable={props.onUnavailable}
      />
      <Show when={props.note}><span class="zb-note" role="status">{props.note}</span></Show>
      <Show when={props.error}><span class="zb-error" role="alert">{props.error}</span></Show>
    </div>
  );

  return (
    <article
      class={['zb-card', grid() ? 'is-tile' : 'is-row', { 'is-picked': done(), 'has-issue': Boolean(pick().issue), 'is-blocked': chooser().blocked }]}
      data-zero-line={lineKeyOf(item())}
      data-morph-card="true"
    >
      <Show
        when={grid()}
        fallback={(
          <>
            <span class="zb-art-box" data-morph={lineKeyOf(item())}><ScanImage class="zb-art" src={lineImage(item())} label={name()} letterClass="zero-card-fallback" width="80" height="112" /></span>
            <div class="zb-body" data-morph-text="true">
              <span class="zb-line">
                {placeText()}
                <Show when={quantity() > 1}><span class="zb-take">Take {quantity()}</span></Show>
                <Show when={split()}><span class="zb-split" title="This CardTrader line is split over several places">of {item().itemQuantity}</span></Show>
              </span>
              {nameText()}
              <span class="zb-where">{lineWhere(item())}</span>
              <CardMarks item={item()} price />
              {alsoText()}
            </div>
            <div class="zb-side">
              {ring(false)}
              <Show when={quantity() > 1}><span class="zb-count">{count()}</span></Show>
              {flagButton()}
            </div>
            {extra()}
          </>
        )}
      >
        <header class="zb-tile-head">
          {placeText()}
          {ring(true)}
        </header>
        <button type="button" class="zb-tile-art" tabindex="-1" aria-hidden="true" disabled={off()} onClick={toggle}>
          <span class="zb-art-box" data-morph={lineKeyOf(item())}><ScanImage class="zb-art" src={lineImage(item())} label={name()} letterClass="zero-card-fallback" width="264" height="368" /></span>
          <Show when={quantity() > 1}><span class="zb-take">Take {quantity()}</span></Show>
        </button>
        <div class="zb-body" data-morph-text="true">
          {nameText()}
          <span class="zb-where">{lineWhere(item())}</span>
          <CardMarks item={item()} />
          {alsoText()}
          {extra()}
          <span class="zb-tile-foot">
            <span><strong>{linePrice(item()) || '—'}</strong><Show when={quantity() > 1}> · {count()}</Show></span>
            {flagButton()}
          </span>
        </div>
      </Show>
    </article>
  );
}
