import { createMemo, createSignal, For, Show } from 'solid-js';
import { deckCardImageUrl, groupDeckItems, ownedShareLabel, sectionCount } from './deck-format.js';
import DeckMoney from './DeckMoney.jsx';
import DeckStats from './DeckStats.jsx';
import {
  AlertCircleIcon,
  CartIcon,
  ChartIcon,
  CheckCircleIcon,
  ExportIcon,
  ImportIcon,
  InfoCircleIcon,
  ShareIcon,
} from './DeckIcons.jsx';

/** Shared deck side panel (desktop right column & phone bottom sheet). */
export default function DeckPanel(props) {
  const [tab, setTab] = createSignal('cards');
  const [dragOverSec, setDragOverSec] = createSignal('');
  const [highlightedKeys, setHighlightedKeys] = createSignal(new Set());

  const sections = () => {
    const base = Array.isArray(props.format?.sections) ? props.format.sections : [{ key: 'main', label: 'Main', min: 0, max: null }];
    return [...base, { key: 'bench', label: 'Maybe', min: 0, max: null }];
  };

  const grouped = createMemo(() => groupDeckItems(props.deck));
  const flaggedSet = createMemo(() => {
    const set = new Set();
    for (const issue of props.issues || []) {
      for (const k of issue.keys || []) set.add(k);
    }
    return set;
  });

  const errors = () => (props.issues || []).filter((i) => i.level === 'error');
  const notes = () => (props.issues || []).filter((i) => i.level !== 'error');

  function sectionTargetLabel(sec) {
    const c = sectionCount(props.deck, sec.key);
    if (sec.key === 'bench') return String(c);
    if (sec.min === sec.max && sec.max) return `${c}/${sec.max}`;
    if (sec.max) return `${c}/${sec.min}-${sec.max}`;
    if (sec.min) return `${c}/${sec.min}+`;
    return String(c);
  }

  function highlightIssue(issue) {
    const keys = new Set(issue?.keys || []);
    setHighlightedKeys(keys);
    setTab('cards');
    if (keys.size) {
      setTimeout(() => setHighlightedKeys(new Set()), 2200);
    }
  }

  function onDragStart(event, item) {
    event.dataTransfer?.setData('application/json', JSON.stringify({ key: item.key, from: item.section }));
    if (event.dataTransfer) event.dataTransfer.effectAllowed = 'move';
  }

  function onDrop(event, toSection) {
    event.preventDefault();
    setDragOverSec('');
    try {
      const data = JSON.parse(event.dataTransfer?.getData('application/json') || '{}');
      if (data.key && data.from && data.from !== toSection) {
        props.onMove?.(data.key, data.from, toSection);
      }
    } catch {
      // ignore invalid drag payload
    }
  }

  return (
    <div class="dk-panel">
      <div class="dk-panel-tools">
        <div class="dk-seg" role="tablist" aria-label="Deck view">
          <button
            type="button"
            role="tab"
            aria-selected={String(tab() === 'cards')}
            class={{ on: tab() === 'cards' }}
            onClick={() => setTab('cards')}
          >
            List
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={String(tab() === 'stats')}
            class={{ on: tab() === 'stats' }}
            onClick={() => setTab('stats')}
          >
            <ChartIcon size={14} /> Stats
          </button>
        </div>

        <div class="dk-panel-icon-actions">
          <button type="button" class="dk-icon-btn" title="Import" aria-label="Import list" onClick={props.onImport}>
            <ImportIcon size={16} />
          </button>
          <button type="button" class="dk-icon-btn" title="Export" aria-label="Export list" onClick={props.onExport}>
            <ExportIcon size={16} />
          </button>
          <button type="button" class="dk-icon-btn" title="Share" aria-label="Share deck" onClick={props.onShare}>
            <ShareIcon size={16} />
          </button>
        </div>
      </div>

      <div class="dk-summary-strip">
        <div class="dk-summary-price">
          <DeckMoney pkn={props.totalPkn} />
        </div>
        <Show when={props.owned?.needed > 0}>
          <span class="dk-owned-pill">{ownedShareLabel(props.owned)}</span>
        </Show>
        <button
          type="button"
          class="btn dk-buy-btn"
          disabled={props.buying || !props.buyCount}
          onClick={props.onBuyMissing}
        >
          <CartIcon size={15} />
          <span>{props.buying ? 'Adding…' : (props.missingCount > 0 ? `Buy ${props.missingCount}` : (props.owned?.needed > 0 ? 'All owned' : 'Buy'))}</span>
        </button>
      </div>

      <Show when={props.buyReport}>
        {(rep) => (
          <div class={['dk-buy-report', rep().missing?.length ? 'is-warn' : 'is-ok']} role="status">
            <strong>{rep().summary}</strong>
            <Show when={rep().missing?.length > 0}>
              <ul class="dk-missing-list">
                <For each={rep().missing}>
                  {(m) => <li>{m.qty}× {m.name}</li>}
                </For>
              </ul>
            </Show>
            <Show when={rep().added > 0}>
              <a class="dk-cart-link" href="/cart">View cart →</a>
            </Show>
          </div>
        )}
      </Show>

      <Show when={(props.issues || []).length > 0} fallback={(
        <div class="dk-ready-chip">
          <CheckCircleIcon size={15} />
          <span>Ready</span>
        </div>
      )}>
        <div class="dk-to-finish" aria-label="To finish">
          <For each={[...errors(), ...notes()].slice(0, 6)}>
            {(issue) => (
              <button
                type="button"
                class={['dk-issue-chip', issue.level === 'error' ? 'is-error' : 'is-note']}
                onClick={() => highlightIssue(issue)}
              >
                <Show when={issue.level === 'error'} fallback={<InfoCircleIcon size={14} />}>
                  <AlertCircleIcon size={14} />
                </Show>
                <span>{issue.text}</span>
              </button>
            )}
          </For>
        </div>
      </Show>

      <Show
        when={tab() === 'cards'}
        fallback={<DeckStats deck={props.deck} index={props.index} />}
      >
        <div class="dk-sections">
          <For each={sections()}>
            {(sec) => {
              const rows = () => grouped().get(sec.key) || [];
              const otherSections = () => sections().filter((s) => s.key !== sec.key);
              return (
                <section
                  class={['dk-section', { 'is-drop': dragOverSec() === sec.key }]}
                  data-section={sec.key}
                  onDragOver={(e) => { e.preventDefault(); setDragOverSec(sec.key); }}
                  onDragLeave={() => { if (dragOverSec() === sec.key) setDragOverSec(''); }}
                  onDrop={(e) => onDrop(e, sec.key)}
                >
                  <header class="dk-section-head">
                    <h4>{sec.label}</h4>
                    <span class="dk-section-badge">{sectionTargetLabel(sec)}</span>
                  </header>

                  <Show
                    when={rows().length > 0}
                    fallback={<div class="dk-section-empty">Drop cards here</div>}
                  >
                    <ul class="dk-line-list">
                      <For each={rows()}>
                        {(item) => {
                          const card = () => props.index?.byKey?.get(item.key) || item;
                          const img = () => deckCardImageUrl(item.image || card()?.image);
                          const unitPkn = () => Number(props.priceMap?.[String(item.cardId)]) || 0;
                          const isFlagged = () => flaggedSet().has(item.key);
                          const isHot = () => highlightedKeys().has(item.key);
                          const ownLine = () => props.ownedByLine?.get(`${item.section}::${item.key}`);

                          return (
                            <li
                              class={['dk-line', { 'is-flagged': isFlagged(), 'is-hot': isHot() }]}
                              draggable="true"
                              onDragStart={(e) => onDragStart(e, item)}
                            >
                              <button
                                type="button"
                                class="dk-line-main"
                                onClick={() => props.onInspect?.(card(), item)}
                              >
                                <span class="dk-line-thumb">
                                  <Show when={img()}>
                                    <img src={img()} alt="" loading="lazy" />
                                  </Show>
                                </span>
                                <span class="dk-line-info">
                                  <span class="dk-line-name">{item.name}</span>
                                  <span class="dk-line-sub">
                                    <span>{item.number || item.set}</span>
                                    <Show when={ownLine()}>
                                      <span class={['dk-own-dot', `is-${ownLine().status}`]}>
                                        {ownLine().status === 'missing' ? '0' : `${ownLine().exact + ownLine().other}/${ownLine().needed}`}
                                      </span>
                                    </Show>
                                    <Show when={unitPkn() > 0}>
                                      <DeckMoney pkn={unitPkn() * item.qty} compact />
                                    </Show>
                                  </span>
                                </span>
                              </button>

                              <div class="dk-line-ctrl">
                                <button
                                  type="button"
                                  class="dk-step-btn"
                                  aria-label={`Remove ${item.name}`}
                                  onClick={() => props.onDec?.(item)}
                                >
                                  −
                                </button>
                                <span class="dk-line-qty">{item.qty}</span>
                                <button
                                  type="button"
                                  class="dk-step-btn"
                                  aria-label={`Add ${item.name}`}
                                  onClick={() => props.onInc?.(item)}
                                >
                                  +
                                </button>
                                <Show when={otherSections().length > 0}>
                                  <select
                                    class="dk-move-select"
                                    aria-label={`Move ${item.name} to section`}
                                    value={sec.key}
                                    onChange={(e) => {
                                      const next = e.currentTarget.value;
                                      if (next && next !== sec.key) props.onMove?.(item.key, sec.key, next);
                                    }}
                                  >
                                    <For each={sections()}>
                                      {(opt) => <option value={opt.key}>{opt.label}</option>}
                                    </For>
                                  </select>
                                </Show>
                              </div>
                            </li>
                          );
                        }}
                      </For>
                    </ul>
                  </Show>
                </section>
              );
            }}
          </For>
        </div>
      </Show>
    </div>
  );
}
