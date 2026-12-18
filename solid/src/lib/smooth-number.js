import { createEffect, createSignal } from 'solid-js';

/**
 * Pure easing step for smooth real-time numeric interpolation (inspired by
 * franciscop/ola, MIT). Returns the interpolated value at elapsedMs / durationMs
 * using cubic ease-out, snapping cleanly to target once complete or below epsilon.
 */
export function interpolateSmoothNumber(from, to, elapsedMs, durationMs = 260, epsilon = 0.005) {
  if (!Number.isFinite(to)) return 0;
  if (!Number.isFinite(from) || durationMs <= 0 || Math.abs(to - from) <= epsilon) return to;
  const t = Math.min(1, Math.max(0, elapsedMs / durationMs));
  if (t >= 1) return to;
  const eased = 1 - (1 - t) ** 3;
  const next = from + (to - from) * eased;
  return Math.abs(to - next) <= epsilon ? to : next;
}

function prefersReducedMotion() {
  return typeof window !== 'undefined'
    && typeof window.matchMedia === 'function'
    && window.matchMedia('(prefers-reduced-motion: reduce)').matches;
}

/**
 * Reactive SolidJS signal that smoothly interpolates toward `source()`.
 * Zero external dependencies; cancels cleanly on rapid updates or unmount,
 * and snaps immediately when prefers-reduced-motion is enabled or on first value.
 */
export function createSmoothNumber(source, options = {}) {
  const duration = Number.isFinite(options.duration) ? options.duration : 280;
  const epsilon = Number.isFinite(options.epsilon) ? options.epsilon : 0.005;
  const initial = Number(source()) || 0;
  const [display, setDisplay] = createSignal(initial);
  let seeded = initial > 0;

  createEffect(source, (rawTarget) => {
    const target = Number(rawTarget) || 0;
    const startVal = display();
    if (
      !seeded
      || target <= 0
      || startVal <= 0
      || Math.abs(target - startVal) <= epsilon
      || prefersReducedMotion()
      || typeof requestAnimationFrame !== 'function'
    ) {
      seeded = target > 0;
      setDisplay(target);
      return undefined;
    }

    let raf = 0;
    const startedAt = typeof performance !== 'undefined' ? performance.now() : Date.now();
    const tick = (now) => {
      const elapsed = now - startedAt;
      const next = interpolateSmoothNumber(startVal, target, elapsed, duration, epsilon);
      setDisplay(next);
      if (next !== target) {
        raf = requestAnimationFrame(tick);
      }
    };
    raf = requestAnimationFrame(tick);
    return () => {
      if (raf) cancelAnimationFrame(raf);
    };
  });

  return display;
}
