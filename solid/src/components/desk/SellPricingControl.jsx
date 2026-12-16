import { createMemo, createSignal, For, onSettled, Show } from 'solid-js';
import { EUR_CONTEXT, localizeStrategyName, normalizeStrategy } from '@market/pricer.js';
import { formatSellerPrice } from '@market/seller-currency.js';
import StrategyEditor, { createStrategyEditor } from '../pricer/StrategyEditor.jsx';
import { CloseIcon, PlusIcon, TagIcon } from '../pricer/icons.jsx';
import { strategyTile } from '../pricer/pricer-ui.js';
import { dismissWhileOpen } from './ListingLangPick.jsx';

export const QUICK_PRICE_PRESETS = [
  {
    id: 'preset:match',
    mode: 'match',
    label: 'Pokoin lowest',
    summary: 'Match cheapest live offer (fallback market ref)',
    chips: ['Source: Pokoin / CT lowest', 'Action: Match exact', 'Fallback: Market ref', 'Min: 1 PKN'],
    seed: { name: 'Match Pokoin Lowest', source: 'pokoin', basis: 'offers', action: 'match', amountPct: 0, amountPkn: 0 },
  },
  {
    id: 'preset:undercut5',
    mode: 'undercut5',
    label: 'Undercut -5%',
    summary: '5% below cheapest live offer',
    chips: ['Source: Pokoin / CT lowest', 'Action: Undercut 5%', 'Fallback: Market ref', 'Min: 1 PKN'],
    seed: { name: 'Undercut Lowest 5%', source: 'pokoin', basis: 'offers', action: 'undercut', amountPct: 5, amountPkn: 0 },
  },
  {
    id: 'preset:market',
    mode: 'market',
    label: 'Market ref',
    summary: 'Limitless / market reference price',
    chips: ['Source: Market reference', 'Action: Match exact', 'Fallback: Live lowest', 'Min: 1 PKN'],
    seed: { name: 'Match Cardmarket Trend', source: 'cardmarket', basis: 'trend', action: 'match', amountPct: 0, amountPkn: 0 },
  },
  {
    id: 'preset:plus10',
    mode: 'plus10',
    label: '+10% above low',
    summary: '10% premium over cheapest live offer',
    chips: ['Source: Pokoin / CT lowest', 'Action: Premium +10%', 'Fallback: Market ref', 'Min: 1 PKN'],
    seed: { name: 'Lowest +10% Premium', source: 'pokoin', basis: 'offers', action: 'premium', amountPct: 10, amountPkn: 0 },
  },
];

function Caret() {
  return (
    <svg class="dsp-caret" viewBox="0 0 12 12" width="10" height="10" aria-hidden="true">
      <path fill="currentColor" d="M2.2 4.2 6 8l3.8-3.8" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" fill-opacity="0" />
    </svg>
  );
}

function EyeSlidersIcon() {
  return (
    <svg viewBox="0 0 20 20" width="14" height="14" aria-hidden="true">
      <path
        fill="none"
        stroke="currentColor"
        stroke-width="1.6"
        stroke-linecap="round"
        stroke-linejoin="round"
        d="M2.5 10s2.8-5 7.5-5 7.5 5 7.5 5-2.8 5-7.5 5-7.5-5-7.5-5Z"
      />
      <circle cx="10" cy="10" r="2.2" fill="none" stroke="currentColor" stroke-width="1.6" />
    </svg>
  );
}

function EditIcon() {
  return (
    <svg viewBox="0 0 20 20" width="13" height="13" aria-hidden="true">
      <path
        fill="none"
        stroke="currentColor"
        stroke-width="1.6"
        stroke-linecap="round"
        stroke-linejoin="round"
        d="M13.8 3.6a1.9 1.9 0 0 1 2.7 2.7l-9 9-3.6.9.9-3.6 9-9Z"
      />
    </svg>
  );
}

/**
 * Custom dark/gold Pricing picker with saved strategies, groups, quick presets,
 * plus inline Inspect/Revise and + Create Strategy buttons.
 */
export function SellPricingPick(props) {
  const [open, setOpen] = createSignal(false);
  let root;
  dismissWhileOpen(open, setOpen, () => root);

  const ctx = () => props.ctx || EUR_CONTEXT;
  const strategies = () => props.strategies || [];
  const groups = () => props.groups || [];

  const activeLabel = createMemo(() => {
    const val = String(props.value || 'preset:match');
    if (val.startsWith('strategy:')) {
      const id = val.slice('strategy:'.length);
      const hit = strategies().find((s) => String(s.id) === id);
      if (hit) return localizeStrategyName(hit.name, ctx());
    }
    if (val.startsWith('group:')) {
      const id = val.slice('group:'.length);
      const hit = groups().find((g) => String(g.id) === id);
      if (hit) return hit.name;
    }
    const preset = QUICK_PRICE_PRESETS.find((p) => p.id === val || p.mode === val);
    return preset ? preset.label : 'Pokoin lowest';
  });

  const isSavedStrategy = () => {
    const val = String(props.value || '');
    return val.startsWith('strategy:') || val.startsWith('group:');
  };

  return (
    <div class={['dsp-pick', 'dsp-pricing', { 'is-open': open() }]} ref={(el) => { root = el; }}>
      <div class="dsp-pricing-row">
        <button
          type="button"
          class={['dsp-btn', 'dsp-pricing-btn', { 'is-custom': isSavedStrategy() }]}
          aria-haspopup="listbox"
          aria-expanded={open() ? 'true' : 'false'}
          title={`Pricing strategy: ${activeLabel()}`}
          onClick={() => setOpen((v) => !v)}
        >
          <span class="dsp-pricing-label">{activeLabel()}</span>
          <Caret />
        </button>

        <button
          type="button"
          class="dsp-pricing-act"
          title={isSavedStrategy() ? 'Inspect or revise selected strategy' : 'Inspect pricing rule & live examples'}
          aria-label="Inspect or revise pricing strategy"
          onClick={() => {
            setOpen(false);
            props.onInspectCurrent?.();
          }}
        >
          <EyeSlidersIcon />
        </button>

        <button
          type="button"
          class="dsp-pricing-act is-add"
          title="Create new pricing strategy"
          aria-label="Create new pricing strategy"
          onClick={() => {
            setOpen(false);
            props.onCreate?.();
          }}
        >
          <PlusIcon size={13} />
        </button>
      </div>

      <Show when={open()}>
        <div class="dsp-menu dsp-menu-pricing" role="listbox" aria-label="Pricing strategies">
          <Show when={strategies().length > 0}>
            <div class="dsp-menu-sec">Your strategies</div>
            <For each={strategies()}>
              {(strat) => {
                const choiceId = () => `strategy:${strat.id}`;
                const selected = () => props.value === choiceId();
                const tile = createMemo(() => strategyTile(strat, ctx()));
                return (
                  <div class={['dsp-pricing-opt-row', { 'is-selected': selected() }]}>
                    <button
                      type="button"
                      role="option"
                      class="dsp-pricing-opt-main"
                      aria-selected={selected() ? 'true' : 'false'}
                      onClick={() => {
                        setOpen(false);
                        props.onChange?.(choiceId());
                      }}
                    >
                      <span class="dsp-pricing-opt-text">
                        <strong>
                          {localizeStrategyName(strat.name, ctx())}
                          <Show when={strat._local}>
                            <em class="dsp-local-tag">Local</em>
                          </Show>
                        </strong>
                        <small class="muted">
                          {tile().source}{tile().rules?.[0] ? ` · ${tile().rules[0]}` : ''}
                        </small>
                      </span>
                      <Show when={selected()}><em class="dsp-check" aria-hidden="true">✓</em></Show>
                    </button>
                    <button
                      type="button"
                      class="dsp-pricing-opt-edit"
                      title={`Inspect / revise ${strat.name}`}
                      aria-label={`Inspect or revise ${strat.name}`}
                      onClick={(e) => {
                        e.stopPropagation();
                        setOpen(false);
                        props.onEditStrategy?.(strat);
                      }}
                    >
                      <EditIcon />
                    </button>
                  </div>
                );
              }}
            </For>
          </Show>

          <Show when={groups().length > 0}>
            <div class="dsp-menu-sec">Pricing groups</div>
            <For each={groups()}>
              {(group) => {
                const choiceId = () => `group:${group.id}`;
                const selected = () => props.value === choiceId();
                const strat = () => strategies().find((s) => String(s.id) === String(group.strategyId));
                return (
                  <div class={['dsp-pricing-opt-row', { 'is-selected': selected() }]}>
                    <button
                      type="button"
                      role="option"
                      class="dsp-pricing-opt-main"
                      aria-selected={selected() ? 'true' : 'false'}
                      onClick={() => {
                        setOpen(false);
                        props.onChange?.(choiceId());
                      }}
                    >
                      <span class="dsp-pricing-opt-text">
                        <strong>{group.name}</strong>
                        <small class="muted">
                          {strat() ? localizeStrategyName(strat().name, ctx()) : 'Group strategy'}
                        </small>
                      </span>
                      <Show when={selected()}><em class="dsp-check" aria-hidden="true">✓</em></Show>
                    </button>
                    <Show when={strat()}>
                      {(s) => (
                        <button
                          type="button"
                          class="dsp-pricing-opt-edit"
                          title={`Inspect / revise ${s().name}`}
                          aria-label={`Inspect or revise ${s().name}`}
                          onClick={(e) => {
                            e.stopPropagation();
                            setOpen(false);
                            props.onEditStrategy?.(s());
                          }}
                        >
                          <EditIcon />
                        </button>
                      )}
                    </Show>
                  </div>
                );
              }}
            </For>
          </Show>

          <div class="dsp-menu-sec">Quick rules</div>
          <For each={QUICK_PRICE_PRESETS}>
            {(preset) => {
              const selected = () => props.value === preset.id;
              return (
                <div class={['dsp-pricing-opt-row', { 'is-selected': selected() }]}>
                  <button
                    type="button"
                    role="option"
                    class="dsp-pricing-opt-main"
                    aria-selected={selected() ? 'true' : 'false'}
                    onClick={() => {
                      setOpen(false);
                      props.onChange?.(preset.id);
                    }}
                  >
                    <span class="dsp-pricing-opt-text">
                      <strong>{preset.label}</strong>
                      <small class="muted">{preset.summary}</small>
                    </span>
                    <Show when={selected()}><em class="dsp-check" aria-hidden="true">✓</em></Show>
                  </button>
                  <button
                    type="button"
                    class="dsp-pricing-opt-edit"
                    title={`Inspect ${preset.label}`}
                    aria-label={`Inspect ${preset.label}`}
                    onClick={(e) => {
                      e.stopPropagation();
                      setOpen(false);
                      props.onInspectPreset?.(preset);
                    }}
                  >
                    <EyeSlidersIcon />
                  </button>
                </div>
              );
            }}
          </For>

          <div class="dsp-pricing-foot">
            <button
              type="button"
              class="dsp-pricing-foot-btn is-gold"
              onClick={() => {
                setOpen(false);
                props.onCreate?.();
              }}
            >
              <PlusIcon size={13} /> New strategy
            </button>
            <a class="dsp-pricing-foot-link" href="/mypokoin/pricer" target="_blank" rel="noopener noreferrer">
              Pricer ↗
            </a>
          </div>
        </div>
      </Show>
    </div>
  );
}

/**
 * Modal for Creating, Inspecting, or Revising a pricing strategy directly from
 * the Sell Desk — uses Pokoin's real <StrategyEditor /> component.
 */
function SellStrategyEditorBody(props) {
  const editor = createStrategyEditor({
    strategy: props.strategy || null,
    ctx: () => props.ctx || EUR_CONTEXT,
    strategies: () => props.strategies || [],
    save: async (draft) => props.onSaveStrategy(normalizeStrategy(draft)),
    onSaved: (saved) => {
      props.onSavedStrategy?.(saved);
    },
    onBack: () => props.onClose?.(),
  });
  return <StrategyEditor editor={editor} heading={false} />;
}

export function SellStrategyModal(props) {
  onSettled(() => {
    const onKey = (e) => {
      if (e.key === 'Escape') props.onClose?.();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

  const isEditorMode = () => props.mode === 'create' || props.mode === 'edit';

  const preset = () => props.preset || QUICK_PRICE_PRESETS[0];
  const sampleRows = () => (props.sampleRows || []).slice(0, 4);

  return (
    <div
      class="pricer-modal-backdrop"
      role="presentation"
      onClick={(e) => {
        if (e.target === e.currentTarget) props.onClose?.();
      }}
    >
      <div class="pricer-modal dsp-strategy-modal" role="dialog" aria-modal="true" aria-label="Pricing strategy">
        <header class="pricer-modal-head">
          <div class="pricer-modal-mark" aria-hidden="true">
            <TagIcon size={18} />
          </div>
          <div class="pricer-modal-title">
            <h2>
              <Show
                when={isEditorMode()}
                fallback={`Inspect · ${preset().label}`}
              >
                {props.strategy?.id ? `Revise · ${props.strategy.name}` : 'New pricing strategy'}
              </Show>
            </h2>
            <p class="pricer-modal-lede">
              <Show
                when={isEditorMode()}
                fallback={preset().summary}
              >
                {props.signedIn
                  ? 'Saved directly to your Pokoin Pricer and applied immediately to this deck.'
                  : 'Test and apply to this batch now (sign in to save permanently to your Pokoin Pricer).'}
              </Show>
            </p>
          </div>
          <button type="button" class="pricer-modal-close" aria-label="Close" onClick={() => props.onClose?.()}>
            <CloseIcon size={18} />
          </button>
        </header>

        <div class="pricer-modal-body">
          <Show
            when={isEditorMode()}
            fallback={(
              <div class="dsp-inspect-body">
                <div class="dsp-inspect-chips">
                  <For each={preset().chips}>
                    {(chip) => <span class="pricer-chip">{chip}</span>}
                  </For>
                </div>

                <Show when={sampleRows().length > 0}>
                  <div class="dsp-inspect-preview">
                    <h4>Live preview on cards in this deck</h4>
                    <div class="dsp-inspect-rows">
                      <For each={sampleRows()}>
                        {(r) => (
                          <div class="dsp-inspect-row">
                            <span class="dsp-inspect-card">
                              <strong>{r.name}</strong>
                              <small class="muted">{[r.set, r.num].filter(Boolean).join(' ')}</small>
                            </span>
                            <span class="dsp-inspect-calc">
                              <small class="muted">
                                Base {r.basePkn > 0 ? formatSellerPrice(r.basePkn, props.currency) : '—'}
                              </small>
                              <span class="dsp-inspect-arrow">→</span>
                              <strong>
                                {r.resultPkn > 0 ? formatSellerPrice(r.resultPkn, props.currency) : '—'}
                              </strong>
                            </span>
                          </div>
                        )}
                      </For>
                    </div>
                  </div>
                </Show>

                <Show when={(props.strategies || []).length > 0}>
                  <div class="dsp-inspect-saved">
                    <h4>Your saved strategies ({props.strategies.length})</h4>
                    <div class="dsp-inspect-saved-list">
                      <For each={props.strategies}>
                        {(s) => (
                          <div class="dsp-inspect-saved-row">
                            <div>
                              <strong>{localizeStrategyName(s.name, props.ctx || EUR_CONTEXT)}</strong>
                              <small class="muted">
                                {strategyTile(s, props.ctx || EUR_CONTEXT).source} · {(strategyTile(s, props.ctx || EUR_CONTEXT).rules || []).join(' · ')}
                              </small>
                            </div>
                            <div class="dsp-inspect-saved-acts">
                              <button type="button" class="deck-sell-chip-btn" onClick={() => props.onSwitchToEdit?.(s)}>
                                Revise
                              </button>
                              <button type="button" class="deck-sell-chip-btn is-gold" onClick={() => props.onApplyStrategy?.(s)}>
                                Apply
                              </button>
                            </div>
                          </div>
                        )}
                      </For>
                    </div>
                  </div>
                </Show>

                <div class="dsp-inspect-actions">
                  <button
                    type="button"
                    class="btn deck-btn-cart"
                    onClick={() => props.onCustomizePreset?.(preset())}
                  >
                    <PlusIcon size={14} /> Customize as new strategy
                  </button>
                  <button type="button" class="btn ghost" onClick={() => props.onClose?.()}>
                    Close
                  </button>
                </div>
              </div>
            )}
          >
            <SellStrategyEditorBody
              strategy={props.strategy}
              ctx={props.ctx}
              strategies={props.strategies}
              onSaveStrategy={props.onSaveStrategy}
              onSavedStrategy={props.onSavedStrategy}
              onClose={props.onClose}
            />
          </Show>
        </div>
      </div>
    </div>
  );
}
