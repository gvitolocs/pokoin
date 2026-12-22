import { createSignal, For, onSettled, Show } from 'solid-js';
import { fetchCardTraderSyncDecisions, submitCardTraderSyncDecisions } from '@market/api.js';

const PENDING = 'pending';
const CHOICES = [
  { decision: 'import_to_pokoin', action: 'List on Pokoin', pill: 'Listed on Pokoin' },
  { decision: 'keep_ct_only', action: 'CT only', pill: 'Kept on CT only' },
  { decision: 'remove_from_ct', action: 'Remove CT', pill: 'Removed from CT' },
];
const BULK_CHOICES = [
  { decision: 'import_to_pokoin', action: 'List all on Pokoin' },
  { decision: 'keep_ct_only', action: 'Keep all CT only' },
  { decision: 'remove_from_ct', action: 'Remove all from CT' },
];
/** Server aliases for the same three remembered choices. */
const DECISION_ALIASES = {
  import_to_pokoin: 'import_to_pokoin',
  listed: 'import_to_pokoin',
  list: 'import_to_pokoin',
  keep_ct_only: 'keep_ct_only',
  keep: 'keep_ct_only',
  remove_from_ct: 'remove_from_ct',
  removed: 'remove_from_ct',
  remove: 'remove_from_ct',
};
const MISMATCH_TAGS = {
  ct_only: 'Not on Pokoin',
  off_sale_on_pokoin: 'Off-sale on Pokoin',
};
const PREVIEW_LIMIT = 6;

function decisionOf(row) {
  const raw = String(row?.decision || row?.status || '').trim();
  if (!raw || raw === PENDING) return PENDING;
  return DECISION_ALIASES[raw] || PENDING;
}

function normalizeItem(row) {
  const id = String(row?.ctProductId || row?.ct_product_id || row?.productId || '');
  return {
    ctProductId: id,
    cardName: String(row?.cardName || row?.name || ''),
    setName: String(row?.setName || row?.set || ''),
    condition: String(row?.condition || ''),
    language: String(row?.language || ''),
    qty: Number(row?.ctQuantity ?? row?.ct_quantity ?? row?.qty ?? row?.quantity ?? 1) || 1,
    cardImageUrl: String(row?.cardImageUrl || row?.imageUrl || ''),
    mismatchKind: String(row?.mismatchKind || row?.mismatch_kind || ''),
    decision: decisionOf(row),
  };
}

function liveRows(payload) {
  const rows = Array.isArray(payload) ? payload : (payload?.decisions || payload?.items || []);
  return (Array.isArray(rows) ? rows : []).map(normalizeItem).filter((row) => row.ctProductId);
}

const choiceFor = (decision) => CHOICES.find((row) => row.decision === decision);

/**
 * The interactive CardTrader sync review inside a Poko bubble: every listing
 * CardTrader holds that Pokoin does not, with the seller's remembered choice per
 * item (and in bulk). Live decisions come from the API so a choice survives a
 * reload and another device; the prompt's own `metadata.items` is the fallback
 * while that endpoint is unreachable.
 */
export default function PokoSyncDecisionCard(props) {
  const [items, setItems] = createSignal((props.event?.metadata?.items || []).map(normalizeItem).filter((row) => row.ctProductId));
  const [busy, setBusy] = createSignal('');
  const [error, setError] = createSignal('');
  const [showAll, setShowAll] = createSignal(false);
  const [changing, setChanging] = createSignal('');

  const pendingItems = () => items().filter((row) => row.decision === PENDING);
  const visibleItems = () => (showAll() ? items() : items().slice(0, PREVIEW_LIMIT));
  const hiddenCount = () => Math.max(0, items().length - PREVIEW_LIMIT);

  onSettled(() => { (async () => {
    if (!props.signedIn?.()) return;
    try {
      const token = await props.getBearer?.();
      if (!token) return;
      const payload = await fetchCardTraderSyncDecisions(token, { status: 'all' });
      const live = liveRows(payload);
      if (!live.length) return;
      const byId = new Map(live.map((row) => [row.ctProductId, row.decision]));
      const preview = items().map((row) => ({
        ...row,
        decision: byId.get(row.ctProductId) || row.decision,
      }));
      const seen = new Set(preview.map((row) => row.ctProductId));
      // A prompt truncated at 25 items still owes the seller the rest of the queue.
      const rest = live.filter((row) => !seen.has(row.ctProductId) && row.decision === PENDING);
      setItems([...preview, ...rest]);
    } catch (_) {
      /* the prompt preview stays on screen */
    }
    })();
  });

  async function submit(body, key) {
    const token = await props.getBearer?.();
    if (!token) throw new Error('Sign in to answer this.');
    setBusy(key);
    setError('');
    try {
      const result = await submitCardTraderSyncDecisions(body, token);
      const failedIds = new Set(
        (Array.isArray(result?.failed) ? result.failed : [])
          .map((row) => String(row?.ctProductId || ''))
          .filter(Boolean),
      );
      const applied = Array.isArray(body.decisions) ? body.decisions : null;
      if (applied) {
        const byId = new Map(
          applied
            .map((row) => [String(row.ctProductId), row.decision])
            .filter(([id]) => !failedIds.has(id)),
        );
        setItems((current) => current.map((row) => (byId.has(row.ctProductId) ? { ...row, decision: byId.get(row.ctProductId) } : row)));
      } else if (body.applyToAllPending) {
        const decision = body.applyToAllPending;
        setItems((current) => current.map((row) => (row.decision === PENDING && !failedIds.has(row.ctProductId) ? { ...row, decision } : row)));
      }
      if (failedIds.size) {
        const firstErr = result.failed.find((row) => row?.error)?.error;
        setError(firstErr || `${failedIds.size} item(s) could not be updated; try again.`);
      }
      setChanging('');
      props.onUpdated?.(result?.pendingCount);
      return result;
    } finally {
      setBusy('');
    }
  }

  async function choose(row, decision) {
    try {
      await submit({ decisions: [{ ctProductId: row.ctProductId, decision }] }, row.ctProductId);
    } catch (err) {
      setError(err?.message || 'That choice was not saved.');
    }
  }

  async function chooseAll(decision) {
    try {
      await submit({ applyToAllPending: decision }, 'all');
    } catch (err) {
      setError(err?.message || 'That bulk choice was not saved.');
    }
  }

  return (
    <div class="poko-sync-card">
      <div class="poko-sync-head">
        <strong>CardTrader sync review</strong>
        <Show
          when={pendingItems().length}
          fallback={<span class="poko-sync-pill is-done">All handled</span>}
        >
          <span class="poko-sync-pill">{pendingItems().length} waiting</span>
        </Show>
      </div>
      <Show when={pendingItems().length >= 2}>
        <div class="poko-sync-bulk">
          <For each={BULK_CHOICES}>
            {(choice) => (
              <button
                type="button"
                disabled={Boolean(busy())}
                onClick={() => chooseAll(choice.decision)}
              >
                {busy() === 'all' ? '…' : choice.action}
              </button>
            )}
          </For>
        </div>
      </Show>
      <Show when={error()}><p class="poko-sync-error" role="alert">{error()}</p></Show>
      <ul class="poko-sync-list">
        <For each={visibleItems()}>
          {(row) => {
            const choice = choiceFor(row.decision);
            const tag = MISMATCH_TAGS[row.mismatchKind];
            const meta = [row.setName, row.condition, row.language].filter(Boolean).join(' · ');
            // A removed listing is resolved; the other two can still be switched.
            const switchable = row.decision !== PENDING && row.decision !== 'remove_from_ct';
            const open = row.decision === PENDING || (switchable && changing() === row.ctProductId);
            return (
              <li class="poko-sync-row">
                <Show when={row.cardImageUrl}>
                  <img class="poko-sync-thumb" src={row.cardImageUrl} alt="" loading="lazy" />
                </Show>
                <span class="poko-sync-copy">
                  <strong>{row.cardName || 'CardTrader listing'}</strong>
                  <em>
                    {meta}
                    {row.qty > 1 ? ` ×${row.qty}` : ''}
                    <Show when={tag}><span class="poko-sync-tag">{tag}</span></Show>
                  </em>
                </span>
                <Show
                  when={open}
                  fallback={(
                    <span class="poko-sync-actions is-decided">
                      <span class="poko-sync-pill">{choice?.pill || 'Decided'}</span>
                      <Show when={switchable}>
                        <button
                          type="button"
                          class="poko-sync-change"
                          disabled={Boolean(busy())}
                          onClick={() => setChanging(row.ctProductId)}
                        >
                          Change
                        </button>
                      </Show>
                    </span>
                  )}
                >
                  <span class="poko-sync-actions">
                    <For each={CHOICES}>
                      {(option) => (
                        <button
                          type="button"
                          disabled={Boolean(busy())}
                          onClick={() => choose(row, option.decision)}
                        >
                          {busy() === row.ctProductId ? '…' : option.action}
                        </button>
                      )}
                    </For>
                  </span>
                </Show>
              </li>
            );
          }}
        </For>
      </ul>
      <Show when={hiddenCount() > 0}>
        <button type="button" class="poko-sync-more" onClick={() => setShowAll((value) => !value)}>
          {showAll() ? 'Show less' : `Show ${hiddenCount()} more`}
        </button>
      </Show>
    </div>
  );
}