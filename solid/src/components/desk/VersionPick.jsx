import { createSignal, For, Show } from 'solid-js';
import { versionOptionLabel } from '@market/card-versions.js';
import { dismissWhileOpen } from './ListingLangPick.jsx';

/** Themed card printing / version selector (replaces the OS-native <select>). */
export default function VersionPick(props) {
  const [open, setOpen] = createSignal(false);
  let root;
  dismissWhileOpen(open, setOpen, () => root);

  const currentRow = () => (props.rows || []).find((row) => String(row.id) === String(props.value));
  const currentLabel = () => {
    const hit = currentRow();
    return hit ? versionOptionLabel(hit) : (props.fallbackLabel || '');
  };

  function pick(row) {
    setOpen(false);
    if (!row || String(row.id) === String(props.value)) return;
    props.onPick(row);
  }

  return (
    <div class={['version-pick', { 'is-open': open() }]} ref={(el) => { root = el; }}>
      <button
        type="button"
        class="collector-badge version-badge version-pick-btn"
        aria-haspopup="listbox"
        aria-expanded={open() ? 'true' : 'false'}
        aria-label="Version"
        onClick={() => setOpen((next) => !next)}
      >
        <span class="version-pick-label">{currentLabel()}</span>
        <svg class="version-pick-caret" viewBox="0 0 12 8" width="11" height="7" aria-hidden="true" focusable="false">
          <path fill="currentColor" d="M1.2 1.6 6 6.4 10.8 1.6" />
        </svg>
      </button>
      <Show when={open()}>
        <ul class="lang-pick-menu version-pick-menu" role="listbox" aria-label="Version">
          <For each={props.rows || []} keyed={(row) => String(row.id)}>
            {(row) => {
              const selected = () => String(row().id) === String(props.value);
              return (
                <li>
                  <button
                    type="button"
                    role="option"
                    aria-selected={selected() ? 'true' : 'false'}
                    onPointerEnter={() => props.onWarm?.(row())}
                    onClick={() => pick(row())}
                  >
                    <span class="version-pick-opt">{versionOptionLabel(row())}</span>
                    <Show when={selected()}><em class="version-pick-check" aria-hidden="true">✓</em></Show>
                  </button>
                </li>
              );
            }}
          </For>
        </ul>
      </Show>
    </div>
  );
}
