/** Above the panel stand Poko and the bubble, below it the logo. In CSS pixels at full size. */
const ABOVE = 112;
const BELOW = 88;
/** Smaller than this the panel is hard to use; then the page scrolls instead. */
export const SMALLEST = 0.62;

/** How large the sign-in panel may be drawn so that all of it fits a window of this height. */
export function fitScale(windowHeight, panelHeight) {
  const need = ABOVE + panelHeight + BELOW;
  if (!(windowHeight > 0) || !(panelHeight > 0)) return 1;
  return Math.max(SMALLEST, Math.min(1, Math.floor((windowHeight / need) * 1000) / 1000));
}

/**
 * Keeps `root` (the sign-in page) as tall as the window on a computer: `--as-fit` is the size of the panel, and the class
 * `is-low` says that even the smallest one does not fit. `panel` changes its height with what it shows. Returns the undo.
 */
export function keepFitting(root, panel, win = window) {
  const fit = () => {
    const height = panel.offsetHeight;
    const scale = fitScale(win.innerHeight, height);
    root.style.setProperty('--as-fit', scale);
    root.classList.toggle('is-low', scale * (ABOVE + height + BELOW) > win.innerHeight + 1);
  };
  fit();
  const observer = typeof win.ResizeObserver === 'function' ? new win.ResizeObserver(fit) : null;
  observer?.observe(panel);
  win.addEventListener('resize', fit);
  return () => {
    observer?.disconnect();
    win.removeEventListener('resize', fit);
  };
}
