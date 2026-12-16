import { createEffect, createSignal, onSettled, Show } from 'solid-js';
import { Portal } from '@solidjs/web';
import { scanZoomBox, SCAN_ZOOM_DELAY_MS } from '@market/scan-thumb-zoom.js';
import { suggestHoverAllowed } from '@market/suggest-hover.js';
import CardArt from './CardArt.jsx';

/**
 * CardTrader-style hover zoom: wrap a
 * small thumbnail; on hover (fine pointer, desktop viewports) the full scan
 * floats beside the cursor in a fixed `.suggest-hover` portal. The scroll /
 * blur dismiss listeners exist only while the zoom is shown.
 */
export default function ThumbZoom(props) {
  const [box, setBox] = createSignal(null);
  let pointer = { x: 0, y: 0 };
  let timer = null;
  let portal = null;

  function hide() {
    if (timer) {
      clearTimeout(timer);
      timer = null;
    }
    setBox(null);
  }

  function place(x, y) {
    pointer = { x, y };
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    // On narrow split-screen viewports, cap height so the card never crowds out the whole pane.
    const narrowCap = props.allowNarrow && vw < 760
      ? Math.min(Number(props.maxHeight) || 340, Math.round(vw * 0.62))
      : props.maxHeight;
    if (typeof props.anchorRect === 'function') {
      const a = props.anchorRect();
      if (a) {
        const pad = 10;
        const gap = 12;
        const ratio = 63 / 88;
        let h = Math.max(160, Math.min(vh - pad * 2, Number(narrowCap) || 380));
        let w = h * ratio;
        const leftRoom = a.left - gap - pad;
        const rightRoom = vw - a.right - gap - pad;
        let left;
        if (leftRoom >= w) {
          left = a.left - gap - w;
        } else if (rightRoom >= w) {
          left = a.right + gap;
        } else if (leftRoom >= rightRoom && leftRoom >= 140) {
          w = leftRoom;
          h = w / ratio;
          left = pad;
        } else if (rightRoom >= 140) {
          w = rightRoom;
          h = w / ratio;
          left = a.right + gap;
        } else {
          // Neither side has 140px; sit cleanly to the side with more room, clamped into viewport.
          w = Math.min(w, Math.max(170, vw * 0.46));
          h = w / ratio;
          left = leftRoom >= rightRoom ? pad : Math.max(pad, vw - w - pad);
        }
        const top = Math.max(pad, Math.min(y - h / 2, Math.max(pad, vh - h - pad)));
        setBox({ left: Math.round(left), top: Math.round(top), width: Math.round(w), height: Math.round(h) });
        return;
      }
    }
    setBox(scanZoomBox({
      viewportWidth: vw,
      viewportHeight: vh,
      pointerX: x,
      pointerY: y,
      maxHeight: narrowCap,
    }));
  }

  function enter(event) {
    if (props.disabled || !props.src) return;
    const hoverFine = window.matchMedia?.('(hover: hover)').matches !== false;
    if (props.allowNarrow) {
      const anyHover = window.matchMedia?.('(any-hover: hover)').matches !== false;
      if (!hoverFine && !anyHover) return;
    } else if (!suggestHoverAllowed(window.innerWidth, hoverFine)) {
      return;
    }
    pointer = { x: event.clientX, y: event.clientY };
    const delay = props.delayMs != null ? Number(props.delayMs) : SCAN_ZOOM_DELAY_MS;
    if (delay <= 0) {
      place(pointer.x, pointer.y);
      return;
    }
    timer = setTimeout(() => {
      timer = null;
      place(pointer.x, pointer.y);
    }, delay);
  }

  function move(event) {
    pointer = { x: event.clientX, y: event.clientY };
    if (box() && !props.footer) place(event.clientX, event.clientY);
  }

  function leave(event) {
    const next = event.relatedTarget;
    if (next && portal?.contains(next)) return;
    hide();
  }

  function click(event) {
    if (!props.openOnClick || props.disabled || !props.src) return;
    if (event.target?.closest?.('a, button, input, select, textarea, label')) return;
    event.preventDefault();
    event.stopPropagation();
    if (timer) {
      clearTimeout(timer);
      timer = null;
    }
    place(event.clientX, event.clientY);
  }

  createEffect(() => Boolean(box()), (shown) => {
    if (!shown) return undefined;
    const onHide = () => hide();
    // Scrolling (desk table or page) un-anchors the fixed box — hide instead of chase.
    window.addEventListener('scroll', onHide, { capture: true, passive: true });
    window.addEventListener('blur', onHide);
    return () => {
      window.removeEventListener('scroll', onHide, { capture: true });
      window.removeEventListener('blur', onHide);
    };
  });

  onSettled(() => {
    const onStart = () => {
      if (timer) {
        clearTimeout(timer);
        timer = null;
      }
      document.documentElement.classList.add('is-card-dragging');
    };
    const onEnd = () => {
      document.documentElement.classList.remove('is-card-dragging');
      hide();
    };
    window.addEventListener('dragstart', onStart, true);
    window.addEventListener('dragend', onEnd, true);
    return () => {
      // Teardown runs inside this component's owned scope, where Solid 2.0
      // rejects a reactive write; the box is going away with the host anyway.
      if (timer) {
        clearTimeout(timer);
        timer = null;
      }
      document.documentElement.classList.remove('is-card-dragging');
      window.removeEventListener('dragstart', onStart, true);
      window.removeEventListener('dragend', onEnd, true);
    };
  });

  return (
    <span class="thumb-zoom-host" onMouseEnter={enter} onMouseMove={move} onMouseLeave={leave} onClick={click}>
      {props.children}
      <Show when={box() && props.src ? box() : null}>
        {(rect) => (
          <Portal mount={document.body}>
            <div
              ref={(el) => { portal = el; }}
              class={['suggest-hover', { 'is-allow-narrow': Boolean(props.allowNarrow) }]}
              style={{
                left: `${rect().left}px`,
                top: `${rect().top}px`,
                width: `${rect().width}px`,
                height: `${rect().height}px`,
              }}
              aria-hidden={props.footer ? undefined : 'true'}
              onMouseLeave={(event) => {
                const next = event.relatedTarget;
                if (next && event.currentTarget.contains(next)) return;
                hide();
              }}
            >
              <CardArt src={props.src} full={props.full ?? true} alt={props.alt ?? ''} />
              {props.footer}
            </div>
          </Portal>
        )}
      </Show>
    </span>
  );
}
