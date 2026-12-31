import { For, Show } from 'solid-js';
import { homepageDerivativeUrl, ownCatalogImage, preferFullImage } from '@market/image-urls.js';
import { formatOrderMoney } from '@market/order-status.js';
import {
  alsoInLabels,
  issueLabel,
  lineFinishLabel,
  lineIsFoil,
  lineIsReverse,
  lineLocation,
  lineLocationFromPt,
  lineQuantity,
  lineTextFacets,
} from '@market/zero-pick.js';

export function lineImage(item) {
  return homepageDerivativeUrl(ownCatalogImage(
    { id: item?.cardId, name: item?.name || '' },
    preferFullImage(item?.imageUrl || ''),
  ));
}

export function linePrice(item) {
  return item?.lineCents != null ? formatOrderMoney(item.lineCents, item.currency) : '';
}

export function lineWhere(item) {
  return [item?.collectorNumber ? `#${item.collectorNumber}` : '', item?.expansion].filter(Boolean).join(' · ');
}

/** The line's pick location, "No location" when there is none, with a PT tag when it came from Power Tools. */
export function LocationText(props) {
  return (
    <>
      {lineLocation(props.item) || 'No location'}
      <Show when={lineLocationFromPt(props.item)}>
        <small class="zero-pt-tag" title="Location from Power Tools"> PT</small>
      </Show>
    </>
  );
}

/** "take 3", "3 of 5" (a split item), "also in: …" (fallback allocation). */
export function TakeBits(props) {
  const quantity = () => lineQuantity(props.item);
  const split = () => Number(props.item.itemQuantity) > quantity();
  return (
    <>
      <Show when={quantity() > 1}><span class="zero-take">take {quantity()}</span></Show>
      <Show when={split()}>
        <span class="zero-split" title="This CardTrader line is split over several places">{quantity()} of {props.item.itemQuantity}</span>
      </Show>
      <Show when={alsoInLabels(props.item).length}>
        <span class="zero-also">also in: {alsoInLabels(props.item).join(', ')}</span>
      </Show>
    </>
  );
}

/** A holographic pill naming the finish on a foil line, so the picker does not grab the plain copy. */
export function FoilMark(props) {
  const label = () => lineFinishLabel(props.item);
  return (
    <span class="zero-foil" title={label()} aria-label={label()} role="img">
      <span class="zero-foil-text" aria-hidden="true">{label()}</span>
    </span>
  );
}

/** A glowing gold capital R on a reverse holo line, so the picker does not grab the plain copy. */
export function ReverseMark() {
  return (
    <span class="zero-reverse" title="Reverse holo" aria-label="Reverse holo" role="img">
      <span class="zero-reverse-r" aria-hidden="true">R</span>
    </span>
  );
}

export function FacetBadges(props) {
  return (
    <span class="zero-facets">
      <Show when={lineIsReverse(props.item)}><ReverseMark /></Show>
      <Show when={lineIsFoil(props.item)}><FoilMark item={props.item} /></Show>
      <For each={lineTextFacets(props.item)}>{(facet) => <span class="zero-facet">{facet}</span>}</For>
    </span>
  );
}

export function PtPlace(props) {
  const position = () => Number(props.item.powerTools?.position);
  return (
    <Show when={position() > 0}>
      <span
        class={['zero-pt-place', { 'is-warn': Boolean(props.item.powerTools?.mismatch) }]}
        title={props.item.powerTools?.mismatch ? 'In a different place than in Power Tools' : 'Place in Power Tools'}
      >
        PT #{position()}
      </span>
    </Show>
  );
}

export function IssueBadge(props) {
  return (
    <Show when={props.issue}>
      <span class="zero-issue-badge" title={props.issue.note || undefined}>{issueLabel(props.issue)}</span>
    </Show>
  );
}

export function CommentIcon(props) {
  return (
    <span class="zero-comment" title={props.text} aria-label={`Comment: ${props.text}`}>
      <svg viewBox="0 0 24 24" width="15" height="15" aria-hidden="true">
        <path d="M4 5h16v11H9l-5 4z" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linejoin="round" />
      </svg>
    </span>
  );
}

/** What a line can do besides its own box: another copy, the swap dialog, or "Mark unavailable". */
export function PickChoiceButtons(props) {
  return (
    <>
      <Show when={!props.hideChoices && props.chooser.choices.length > 0}>
        <div class="zero-box-choice" role="group" aria-label="Pick from another box">
          <span class="thread-meta">Other copies:</span>
          <For each={props.chooser.choices}>
            {(copy) => (
              <Show
                when={copy.eligible}
                fallback={(
                  <span
                    class="zero-box-off is-out"
                    title={copy.taken ? 'Already picked for another line' : 'This box holds fewer copies than this line'}
                  >
                    {copy.label}
                    <Show when={copy.quantityAvailable != null}> ({copy.quantityAvailable} available)</Show>
                    <Show when={copy.taken}> · taken</Show>
                    <Show when={!copy.taken && copy.short}> · too few</Show>
                  </span>
                )}
              >
                <button class="btn ghost" type="button" disabled={props.busy} onClick={() => props.onPick(props.item, copy.listingId)}>
                  {copy.label}
                  <Show when={copy.quantityAvailable != null}> ({copy.quantityAvailable} available)</Show>
                </button>
              </Show>
            )}
          </For>
        </div>
      </Show>
      <Show when={!props.done && props.swapLink && props.chooser.offers.length > 0}>
        <button class="zero-issue-link" type="button" disabled={props.busy} onClick={() => props.onSwap(props.item)}>
          Picked from another box…
        </button>
      </Show>
      <Show when={props.chooser.blocked && !props.issue}>
        <button class="btn zero-unavailable" type="button" disabled={props.busy} onClick={() => props.onUnavailable?.(props.item)}>
          Mark unavailable
        </button>
      </Show>
    </>
  );
}
