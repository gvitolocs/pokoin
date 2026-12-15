import { GRID_ZOOM_MAX, GRID_ZOOM_MIN, clampGridZoom } from '@market/grid-zoom.js';

/**
 * PowerTools-style 1..9 zoom control for any visual card grid: minus button,
 * range slider, plus button and level readout.
 */
export default function GridZoomControl(props) {
  const level = () => clampGridZoom(props.value);
  const set = (next) => props.onChange?.(clampGridZoom(next));
  return (
    <div class={['grid-zoom-ctrl', props.class || ''].filter(Boolean).join(' ')} role="group" aria-label="Grid zoom">
      <span class="grid-zoom-label">Zoom</span>
      <button
        type="button"
        class="grid-zoom-step"
        disabled={level() <= GRID_ZOOM_MIN}
        aria-label="Zoom out grid"
        title="Smaller cards"
        onClick={() => set(level() - 1)}
      >
        −
      </button>
      <input
        type="range"
        class="grid-zoom-range"
        min={GRID_ZOOM_MIN}
        max={GRID_ZOOM_MAX}
        step={1}
        value={level()}
        aria-label="Card grid zoom level"
        onInput={(event) => set(event.currentTarget.value)}
      />
      <button
        type="button"
        class="grid-zoom-step"
        disabled={level() >= GRID_ZOOM_MAX}
        aria-label="Zoom in grid"
        title="Larger cards"
        onClick={() => set(level() + 1)}
      >
        +
      </button>
      <span class="grid-zoom-num" aria-live="polite">{level()}</span>
    </div>
  );
}
