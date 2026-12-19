import { createEffect } from 'solid-js';

export const FOCUSABLE_SELECTOR = [
  'a[href]',
  'button:not([disabled])',
  'input:not([disabled]):not([type="hidden"])',
  'select:not([disabled])',
  'textarea:not([disabled])',
  '[tabindex]:not([tabindex="-1"])',
].join(', ');

/** Visible, enabled focusable descendants inside `container`. */
export function focusableInside(container) {
  if (!container?.querySelectorAll) return [];
  return [...container.querySelectorAll(FOCUSABLE_SELECTOR)].filter((el) => {
    if (el.hidden || el.getAttribute?.('aria-hidden') === 'true') return false;
    if (typeof el.offsetParent === 'undefined') return true;
    return el.offsetParent !== null || el === document.activeElement;
  });
}

/**
 * Focus the currently selected `[role="option"]` inside a listbox, or the first
 * enabled option if none is selected.
 */
export function focusSelectedOption(listEl) {
  if (!listEl?.querySelector) return null;
  const target = listEl.querySelector('[role="option"][aria-selected="true"]:not([disabled])')
    || listEl.querySelector('[role="option"]:not([disabled])');
  target?.focus?.();
  return target || null;
}

/**
 * Standard WAI-ARIA keyboard navigation for custom `role="listbox"` menus
 * containing `[role="option"]` buttons.
 */
export function handleListboxKeyDown(event, listEl, { onClose, triggerEl } = {}) {
  const options = listEl?.querySelectorAll
    ? [...listEl.querySelectorAll('[role="option"]:not([disabled])')]
    : [];
  const active = typeof document !== 'undefined' ? document.activeElement : null;
  const at = options.indexOf(active);
  const move = (index) => {
    if (!options.length) return;
    event.preventDefault();
    options[(index + options.length) % options.length]?.focus?.();
  };
  if (event.key === 'ArrowDown') {
    move(at < 0 ? 0 : at + 1);
    return true;
  }
  if (event.key === 'ArrowUp') {
    move(at < 0 ? options.length - 1 : at - 1);
    return true;
  }
  if (event.key === 'Home') {
    move(0);
    return true;
  }
  if (event.key === 'End') {
    move(options.length - 1);
    return true;
  }
  if (event.key === 'Escape') {
    event.preventDefault();
    event.stopPropagation();
    onClose?.();
    triggerEl?.focus?.();
    return true;
  }
  if (event.key === 'Tab') {
    onClose?.();
    return false;
  }
  return false;
}

/**
 * Trap focus inside a modal dialog while `open()` is truthy:
 * - moves initial focus inside (preferring `[autofocus]` or the first focusable control)
 * - wraps Tab / Shift+Tab within the dialog
 * - closes on Escape
 * - restores focus to the element that triggered the dialog on close.
 */
export function useDialogFocusTrap(open, getContainer, onEscape) {
  createEffect(open, (isOpen) => {
    if (!isOpen || typeof document === 'undefined') return undefined;
    const previous = document.activeElement;
    const raf = requestAnimationFrame(() => {
      const container = getContainer?.();
      if (!container) return;
      if (container.contains(document.activeElement)) return;
      const items = focusableInside(container);
      const preferred = items.find((el) => el.hasAttribute('autofocus') || el.dataset?.autofocus != null) || items[0];
      if (preferred) {
        preferred.focus();
      } else {
        if (!container.hasAttribute('tabindex')) container.setAttribute('tabindex', '-1');
        container.focus();
      }
    });

    const onKeyDown = (event) => {
      const container = getContainer?.();
      if (!container) return;
      if (event.key === 'Escape') {
        if (onEscape) {
          event.preventDefault();
          event.stopPropagation();
          onEscape();
        }
        return;
      }
      if (event.key !== 'Tab') return;
      const items = focusableInside(container);
      if (!items.length) {
        event.preventDefault();
        return;
      }
      const first = items[0];
      const last = items[items.length - 1];
      if (event.shiftKey) {
        if (document.activeElement === first || !container.contains(document.activeElement)) {
          event.preventDefault();
          last.focus();
        }
      } else if (document.activeElement === last || !container.contains(document.activeElement)) {
        event.preventDefault();
        first.focus();
      }
    };

    document.addEventListener('keydown', onKeyDown, true);
    return () => {
      cancelAnimationFrame(raf);
      document.removeEventListener('keydown', onKeyDown, true);
      if (previous && previous.isConnected && typeof previous.focus === 'function') {
        previous.focus();
      }
    };
  });
}
