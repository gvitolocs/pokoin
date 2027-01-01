import { For, Show } from 'solid-js';
import { useDialogFocusTrap } from '../../lib/a11y.js';
import { deckCardImageUrl, labelize } from './deck-format.js';
import DeckMoney from './DeckMoney.jsx';
import { CloseIcon, OpenIcon } from './DeckIcons.jsx';

/** Card detail modal opened by long press or the info corner button. */
export default function DeckCardModal(props) {
  let dialogRef;
  useDialogFocusTrap(() => Boolean(props.card), () => dialogRef, () => props.onClose?.());

  const statPairs = () => {
    const raw = props.card?.stats;
    if (!raw || typeof raw !== 'object') return [];
    return Object.entries(raw)
      .filter(([, v]) => v !== null && v !== undefined && v !== '' && typeof v !== 'object')
      .slice(0, 8)
      .map(([k, v]) => ({ label: labelize(k), value: v === true ? 'Yes' : String(v) }));
  };

  const printings = () => (Array.isArray(props.card?.printings) ? props.card.printings : []);

  return (
    <Show when={props.card}>
      {(card) => (
        <div class="dk-modal-scrim" onClick={(e) => { if (e.target === e.currentTarget) props.onClose?.(); }}>
          <div
            class="dk-modal dk-card-modal"
            role="dialog"
            aria-modal="true"
            aria-labelledby="dk-card-modal-title"
            ref={(node) => { dialogRef = node; }}
          >
            <header class="dk-modal-head">
              <h3 id="dk-card-modal-title">{card().name}</h3>
              <button type="button" class="dk-icon-btn" aria-label="Close" onClick={() => props.onClose?.()}>
                <CloseIcon size={18} />
              </button>
            </header>

            <div class="dk-card-modal-body">
              <div class="dk-card-modal-art">
                <Show when={deckCardImageUrl(card().image)}>
                  <img src={deckCardImageUrl(card().image)} alt={card().name} />
                </Show>
              </div>

              <div class="dk-card-modal-info">
                <div class="dk-chips">
                  <Show when={card().kind}><span class="dk-chip">{labelize(card().kind)}</span></Show>
                  <Show when={card().cost != null && card().cost !== ''}>
                    <span class="dk-chip">Cost {card().cost}</span>
                  </Show>
                  <For each={card().colors || []}>
                    {(c) => <span class="dk-chip">{labelize(c)}</span>}
                  </For>
                  <Show when={card().number}><span class="dk-chip">{card().number}</span></Show>
                </div>

                <Show when={card().set}>
                  <div class="dk-card-modal-set">{card().set}</div>
                </Show>

                <Show when={props.pricePkn > 0}>
                  <div class="dk-card-modal-price">
                    <DeckMoney pkn={props.pricePkn} />
                  </div>
                </Show>

                <Show when={statPairs().length > 0}>
                  <dl class="dk-stat-grid">
                    <For each={statPairs()}>
                      {(pair) => (
                        <div class="dk-stat-cell">
                          <dt>{pair.label}</dt>
                          <dd>{pair.value}</dd>
                        </div>
                      )}
                    </For>
                  </dl>
                </Show>

                <div class="dk-card-modal-actions">
                  <button type="button" class="btn" onClick={() => props.onAdd?.(card())}>
                    Add{props.qty > 0 ? ` (${props.qty})` : ''}
                  </button>
                  <Show when={props.qty > 0}>
                    <button type="button" class="btn ghost" onClick={() => props.onRemove?.(card())}>
                      −1
                    </button>
                  </Show>
                  <button type="button" class="btn ghost" onClick={() => props.onBench?.(card())}>
                    Maybe
                  </button>
                  <Show when={card().cardId && !props.preview}>
                    <a class="btn ghost" href={`/marketplace/en/cards/${card().cardId}`}>
                      <OpenIcon size={15} />
                      <span>Desk</span>
                    </a>
                  </Show>
                </div>

                <Show when={printings().length > 1}>
                  <div class="dk-printings">
                    <h4>Printings</h4>
                    <div class="dk-printings-row">
                      <For each={printings()}>
                        {(pr) => {
                          const pid = Array.isArray(pr) ? String(pr[0] || '') : String(pr?.cardId || '');
                          const num = Array.isArray(pr) ? pr[1] : pr?.number;
                          const setName = Array.isArray(pr) ? pr[2] : pr?.set;
                          const img = deckCardImageUrl(Array.isArray(pr) ? pr[3] : pr?.image);
                          const isCurrent = () => String(props.selectedCardId || card().cardId) === pid;
                          return (
                            <button
                              type="button"
                              class={['dk-printing-btn', { on: isCurrent() }]}
                              onClick={() => props.onPickPrinting?.(card(), pr)}
                            >
                              <Show when={img}><img src={img} alt={setName || num || ''} /></Show>
                              <span>{num || setName || pid}</span>
                            </button>
                          );
                        }}
                      </For>
                    </div>
                  </div>
                </Show>
              </div>
            </div>
          </div>
        </div>
      )}
    </Show>
  );
}
