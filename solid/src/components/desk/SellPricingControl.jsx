import { createMemo, createSignal, For, onSettled, Show } from 'solid-js';
import { cardImageSrc } from '@market/competitive.js';
import { EUR_CONTEXT, localizeStrategyName, normalizeStrategy, strategyColorHex, withStrategyVisual } from '@market/pricer.js';
import { formatSellerPrice } from '@market/seller-currency.js';
import CardArt from '../CardArt.jsx';
import StrategyEditor, { createStrategyEditor } from '../pricer/StrategyEditor.jsx';
import { SilverPricingGate } from '../pricer/PricerProgressBar.jsx';
import { accountSilver } from '../../stores/account.js';
import { ActionIcon, CloseIcon, PlusIcon, StrategyIcon, TagIcon } from '../pricer/icons.jsx';
import { strategyTile } from '../pricer/pricer-ui.js';
import { dismissWhileOpen } from './ListingLangPick.jsx';

export const QUICK_PRICE_PRESETS = [
  {
    id: 'preset:match',
    mode: 'match',
    tone: 'match',
    badge: '= Low',
    label: 'Pokoin lowest',
    summary: 'Match cheapest offer',
    chips: [
      { tone: 'match', text: 'Pokoin / CT ask' },
      { tone: 'match', text: '= Match' },
      { tone: 'neutral', text: 'Ref fallback' },
      { tone: 'neutral', text: '≥ 1 PKN' },
    ],
    seed: { name: 'Match Pokoin Lowest', source: 'pokoin', basis: 'offers', action: 'match', amountPct: 0, amountPkn: 0 },
  },
  {
    id: 'preset:undercut5',
    mode: 'undercut5',
    tone: 'undercut',
    badge: '−5%',
    label: 'Undercut −5%',
    summary: '5% under lowest',
    chips: [
      { tone: 'match', text: 'Pokoin / CT ask' },
      { tone: 'undercut', text: '↓ −5%' },
      { tone: 'neutral', text: 'Ref fallback' },
      { tone: 'neutral', text: '≥ 1 PKN' },
    ],
    seed: { name: 'Undercut Lowest 5%', source: 'pokoin', basis: 'offers', action: 'undercut', amountPct: 5, amountPkn: 0 },
  },
  {
    id: 'preset:market',
    mode: 'market',
    tone: 'market',
    badge: 'Ref',
    label: 'Market ref',
    summary: 'Market trend estimate',
    chips: [
      { tone: 'market', text: 'Market ref' },
      { tone: 'market', text: '◈ Reference' },
      { tone: 'neutral', text: 'Ask fallback' },
      { tone: 'neutral', text: '≥ 1 PKN' },
    ],
    seed: { name: 'Match Cardmarket Trend', source: 'cardmarket', basis: 'trend', action: 'match', amountPct: 0, amountPkn: 0 },
  },
  {
    id: 'preset:plus10',
    mode: 'plus10',
    tone: 'premium',
    badge: '+10%',
    label: '+10% above',
    summary: '10% above lowest',
    chips: [
      { tone: 'match', text: 'Pokoin / CT ask' },
      { tone: 'premium', text: '↑ +10%' },
      { tone: 'neutral', text: 'Ref fallback' },
      { tone: 'neutral', text: '≥ 1 PKN' },
    ],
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

function EyeIcon() {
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

function RuleToneIcon(props) {
  const tone = () => props.tone || 'match';
  const hex = () => (props.color ? strategyColorHex(props.color, tone()) : '');
  const style = () => (hex() ? { '--strat-color': hex() } : undefined);
  return (
    <span class={['dsp-tone-ico', `is-${tone()}`, { 'has-custom-color': Boolean(hex()) }]} style={style()} aria-hidden="true">
      <Show
        when={props.icon && props.icon !== 'auto'}
        fallback={(
          <Show
            when={tone() === 'market'}
            fallback={<ActionIcon action={tone() === 'undercut' ? 'undercut' : (tone() === 'premium' ? 'premium' : 'match')} size={12} />}
          >
            <svg viewBox="0 0 16 16" width="12" height="12">
              <path fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" d="M2 11.5 6 7.5l3 2.5 5-6" />
            </svg>
          </Show>
        )}
      >
        <StrategyIcon icon={props.icon} action={tone()} size={12} />
      </Show>
    </span>
  );
}

/**
 * Icon-led, color-coded Pricing strategy picker with inline Inspect/Revise and + Create buttons.
 */
export function SellPricingPick(props) {
  const [open, setOpen] = createSignal(false);
  let root;
  dismissWhileOpen(open, setOpen, () => root);

  const ctx = () => props.ctx || EUR_CONTEXT;
  const strategies = () => props.strategies || [];
  const groups = () => props.groups || [];

  const activeInfo = createMemo(() => {
    const val = String(props.value || 'preset:match');
    if (val.startsWith('strategy:')) {
      const id = val.slice('strategy:'.length);
      const hit = strategies().find((s) => String(s.id) === id);
      if (hit) {
        const vis = withStrategyVisual(hit);
        const tile = strategyTile(vis, ctx());
        return {
          label: localizeStrategyName(vis.name, ctx()),
          tone: tile.icon || 'match',
          icon: vis.icon || 'auto',
          color: vis.color || '',
          hex: vis.color ? strategyColorHex(vis.color, tile.icon) : '',
          custom: true,
        };
      }
    }
    if (val.startsWith('group:')) {
      const id = val.slice('group:'.length);
      const hit = groups().find((g) => String(g.id) === id);
      if (hit) return { label: hit.name, tone: 'market', custom: true };
    }
    const preset = QUICK_PRICE_PRESETS.find((p) => p.id === val || p.mode === val) || QUICK_PRICE_PRESETS[0];
    return { label: preset.label, tone: preset.tone, custom: false };
  });

  return (
    <div class={['dsp-pick', 'dsp-pricing', { 'is-open': open() }]} ref={(el) => { root = el; }}>
      <div class="dsp-pricing-row">
        <button
          type="button"
          class={['dsp-btn', 'dsp-pricing-btn', `is-tone-${activeInfo().tone}`, { 'is-custom': activeInfo().custom, 'has-custom-color': Boolean(activeInfo().hex) }]}
          style={activeInfo().hex ? { '--strat-color': activeInfo().hex } : undefined}
          aria-haspopup="listbox"
          aria-expanded={open() ? 'true' : 'false'}
          title={`Pricing: ${activeInfo().label}`}
          onClick={() => setOpen((v) => !v)}
        >
          <RuleToneIcon tone={activeInfo().tone} icon={activeInfo().icon} color={activeInfo().color} />
          <span class="dsp-pricing-label">{activeInfo().label}</span>
          <Caret />
        </button>

        <button
          type="button"
          class="dsp-pricing-act is-inspect"
          title={activeInfo().custom ? 'Revise strategy' : 'Inspect rule'}
          aria-label="Inspect or revise pricing strategy"
          onClick={() => {
            setOpen(false);
            props.onInspectCurrent?.();
          }}
        >
          <EyeIcon />
        </button>

        <button
          type="button"
          class="dsp-pricing-act is-add"
          title="New strategy"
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
                const vis = () => withStrategyVisual(strat);
                const tile = createMemo(() => strategyTile(vis(), ctx()));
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
                      <RuleToneIcon tone={tile().icon} icon={vis().icon} color={vis().color} />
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
                      title={`Revise ${strat.name}`}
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
            <div class="dsp-menu-sec">Groups</div>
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
                      <RuleToneIcon tone="market" />
                      <span class="dsp-pricing-opt-text">
                        <strong>{group.name}</strong>
                        <small class="muted">
                          {strat() ? localizeStrategyName(strat().name, ctx()) : 'Group'}
                        </small>
                      </span>
                      <Show when={selected()}><em class="dsp-check" aria-hidden="true">✓</em></Show>
                    </button>
                    <Show when={strat()}>
                      {(s) => (
                        <button
                          type="button"
                          class="dsp-pricing-opt-edit"
                          title={`Revise ${s().name}`}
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
                    <RuleToneIcon tone={preset.tone} />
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
                    <EyeIcon />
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

/** Concise, visual Create / Inspect / Revise pricing strategy modal. */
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
          <div
            class={['pricer-modal-mark', { 'has-custom-color': Boolean(props.strategy && withStrategyVisual(props.strategy).color) }]}
            style={props.strategy ? { '--strat-color': strategyColorHex(withStrategyVisual(props.strategy).color, props.strategy.action) } : undefined}
            aria-hidden="true"
          >
            <Show when={props.strategy} fallback={<TagIcon size={18} />}>
              {(st) => <StrategyIcon icon={withStrategyVisual(st()).icon} action={st().action} size={18} />}
            </Show>
          </div>
          <div class="pricer-modal-title">
            <div class="dsp-modal-title-row">
              <h2>
                <Show when={isEditorMode()} fallback={preset().label}>
                  {props.strategy?.id ? props.strategy.name : 'New strategy'}
                </Show>
              </h2>
              <Show
                when={isEditorMode()}
                fallback={<span class={`dsp-status-pill is-${preset().tone}`}>{preset().badge}</span>}
              >
                <span class={['dsp-status-pill', props.signedIn ? 'is-synced' : 'is-local']}>
                  {props.signedIn ? '● Pricer sync' : '● Local draft'}
                </span>
              </Show>
            </div>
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
                    {(chip) => <span class={`dsp-rule-chip is-${chip.tone}`}>{chip.text}</span>}
                  </For>
                </div>

                <Show when={sampleRows().length > 0}>
                  <div class="dsp-inspect-preview">
                    <h4>Deck preview</h4>
                    <div class="dsp-inspect-rows">
                      <For each={sampleRows()}>
                        {(r) => (
                          <div class="dsp-inspect-row">
                            <span class="dsp-inspect-card-wrap">
                              <span class="dsp-inspect-thumb">
                                <CardArt src={cardImageSrc(r)} alt="" />
                              </span>
                              <span class="dsp-inspect-card">
                                <strong>{r.name}</strong>
                                <small class="muted">{[r.set, r.num].filter(Boolean).join(' ')}</small>
                              </span>
                            </span>
                            <span class="dsp-inspect-calc">
                              <small class="muted">
                                {r.basePkn > 0 ? formatSellerPrice(r.basePkn, props.currency) : '—'}
                              </small>
                              <span class={`dsp-delta-pill is-${preset().tone}`}>{preset().badge}</span>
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
                    <h4>Saved ({props.strategies.length})</h4>
                    <div class="dsp-inspect-saved-list">
                      <For each={props.strategies}>
                        {(s) => {
                          const vis = () => withStrategyVisual(s);
                          const tile = createMemo(() => strategyTile(vis(), props.ctx || EUR_CONTEXT));
                          return (
                            <div class="dsp-inspect-saved-row">
                              <span class="dsp-inspect-saved-left">
                                <RuleToneIcon tone={tile().icon} icon={vis().icon} color={vis().color} />
                                <div>
                                  <strong>{localizeStrategyName(s.name, props.ctx || EUR_CONTEXT)}</strong>
                                  <small class="muted">
                                    {tile().source}{tile().rules?.[0] ? ` · ${tile().rules[0]}` : ''}
                                  </small>
                                </div>
                              </span>
                              <div class="dsp-inspect-saved-acts">
                                <button type="button" class="deck-sell-chip-btn" onClick={() => props.onSwitchToEdit?.(s)}>
                                  Revise
                                </button>
                                <button type="button" class="deck-sell-chip-btn is-gold" onClick={() => props.onApplyStrategy?.(s)}>
                                  Apply
                                </button>
                              </div>
                            </div>
                          );
                        }}
                      </For>
                    </div>
                  </div>
                </Show>

                <div class="dsp-inspect-actions">
                  <Show when={accountSilver()} fallback={<SilverPricingGate compact />}>
                    <button
                      type="button"
                      class="btn deck-btn-cart"
                      onClick={() => props.onCustomizePreset?.(preset())}
                    >
                      <PlusIcon size={14} /> Customize
                    </button>
                  </Show>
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
