import { createSignal, Show } from 'solid-js';
import { useDialogFocusTrap } from '../../lib/a11y.js';
import CopyFeedback from '../CopyFeedback.jsx';
import { CloseIcon, OpenIcon } from './DeckIcons.jsx';

/** Share modal with public toggle switch and copyable `/decks/<shareId>` link. */
export default function DeckShareModal(props) {
  let dialogRef;
  const [busy, setBusy] = createSignal(false);
  const [copied, setCopied] = createSignal(false);
  const [err, setErr] = createSignal('');

  useDialogFocusTrap(() => Boolean(props.open), () => dialogRef, () => props.onClose?.());

  const shareId = () => props.deck?.shareId || '';
  const sharePath = () => (shareId() ? `/decks/${shareId()}` : '');
  const fullUrl = () => {
    if (!sharePath()) return '';
    const origin = typeof window !== 'undefined' ? window.location.origin : '';
    const suffix = props.preview ? '?deckPreview=1' : '';
    return `${origin}${sharePath()}${suffix}`;
  };

  async function toggleShare() {
    if (busy() || !props.onToggle) return;
    setBusy(true);
    setErr('');
    try {
      await props.onToggle(!shareId());
    } catch (e) {
      setErr(e?.message || 'Share failed');
    } finally {
      setBusy(false);
    }
  }

  async function copyLink() {
    if (!fullUrl()) return;
    try {
      await navigator.clipboard.writeText(fullUrl());
      setCopied(true);
      setTimeout(() => setCopied(false), 1800);
    } catch {
      // ignore clipboard denial
    }
  }

  return (
    <Show when={props.open}>
      <div class="dk-modal-scrim" onClick={(e) => { if (e.target === e.currentTarget) props.onClose?.(); }}>
        <div
          class="dk-modal dk-modal-sm"
          role="dialog"
          aria-modal="true"
          aria-labelledby="dk-share-title"
          ref={(node) => { dialogRef = node; }}
        >
          <header class="dk-modal-head">
            <h3 id="dk-share-title">Share deck</h3>
            <button type="button" class="dk-icon-btn" aria-label="Close" onClick={() => props.onClose?.()}>
              <CloseIcon size={18} />
            </button>
          </header>

          <div class="dk-modal-body">
            <label class="dk-switch-row">
              <span>Public link</span>
              <button
                type="button"
                role="switch"
                aria-checked={String(Boolean(shareId()))}
                class={['dk-switch', { on: Boolean(shareId()) }]}
                disabled={busy()}
                onClick={toggleShare}
              >
                <span class="dk-switch-knob" />
              </button>
            </label>

            <Show when={err()}>
              <div class="dk-inline-err" role="alert">{err()}</div>
            </Show>

            <Show when={shareId()}>
              <div class="dk-share-link-row">
                <input type="text" readonly value={fullUrl()} aria-label="Share link" />
                <button type="button" class="btn ui-copy-btn" data-done={copied() ? '' : undefined} onClick={copyLink}>
                  <CopyFeedback copied={copied()} label="Copy" doneLabel="Copied" />
                </button>
              </div>
              <a class="btn ghost dk-open-shared" href={props.preview ? `${sharePath()}?deckPreview=1` : sharePath()}>
                <OpenIcon size={15} />
                <span>Open shared page</span>
              </a>
            </Show>
          </div>
        </div>
      </div>
    </Show>
  );
}
