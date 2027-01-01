import { createSignal, Show } from 'solid-js';
import { useDialogFocusTrap } from '../../lib/a11y.js';
import { CloseIcon } from './DeckIcons.jsx';

const DISMISS_PX = 96;

/** Phone bottom sheet that can be dragged down to close. */
export default function DeckSheet(props) {
  let panelRef;
  const [dragY, setDragY] = createSignal(0);
  const [dragging, setDragging] = createSignal(false);
  let startY = 0;

  useDialogFocusTrap(() => Boolean(props.open), () => panelRef, () => props.onClose?.());

  function onPointerDown(event) {
    if (event.button != null && event.button !== 0) return;
    startY = event.clientY;
    setDragging(true);
    try { event.currentTarget.setPointerCapture(event.pointerId); } catch { /* ignore */ }
  }

  function onPointerMove(event) {
    if (!dragging()) return;
    const delta = Math.max(0, event.clientY - startY);
    setDragY(delta);
  }

  function onPointerUp(event) {
    if (!dragging()) return;
    const finalY = Math.max(0, event.clientY - startY);
    setDragging(false);
    setDragY(0);
    try { event.currentTarget.releasePointerCapture?.(event.pointerId); } catch { /* ignore */ }
    if (finalY >= DISMISS_PX) props.onClose?.();
  }

  return (
    <Show when={props.open}>
      <div class="dk-sheet-scrim" onClick={(e) => { if (e.target === e.currentTarget) props.onClose?.(); }}>
        <section
          class={['dk-sheet', { 'is-dragging': dragging() }]}
          role="dialog"
          aria-modal="true"
          aria-label={props.title || 'Deck'}
          style={dragY() > 0 ? { transform: `translateY(${dragY()}px)` } : undefined}
          ref={(node) => { panelRef = node; }}
        >
          <div
            class="dk-sheet-handle-area"
            onPointerDown={onPointerDown}
            onPointerMove={onPointerMove}
            onPointerUp={onPointerUp}
            onPointerCancel={() => { setDragging(false); setDragY(0); }}
          >
            <span class="dk-sheet-handle" aria-hidden="true" />
            <div class="dk-sheet-head">
              <strong>{props.title || 'Deck'}</strong>
              <button type="button" class="dk-icon-btn" aria-label="Close deck sheet" onClick={() => props.onClose?.()}>
                <CloseIcon size={18} />
              </button>
            </div>
          </div>
          <div class="dk-sheet-body">{props.children}</div>
        </section>
      </div>
    </Show>
  );
}
