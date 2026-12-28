import { createEffect, For, Show } from 'solid-js';
import { PRINT_LANGS, setPrintLang } from '@market/locale.js';
import { printLang } from '../stores/locale.js';

function FieldLabel(props) {
  return (
    <Show when={props.compact} fallback={props.children}>
      <span class="sr-only">{props.children}</span>
    </Show>
  );
}

/**
 * Keeps a select on its value after its options change. A rarity or set
 * restored on back arrives before the results that list it; React re-applies
 * `value` on every render, so do the same — and like React DOM, a value with
 * no option shows the first one. Call in the component body; bind the
 * returned callback as the select's ref.
 */
function syncSelect(value, options) {
  let el;
  const apply = (next) => {
    if (!el) return;
    el.value = next;
    if (el.selectedIndex < 0 && el.options.length) el.selectedIndex = 0;
  };
  createEffect(() => [value(), options ? options() : null], ([next]) => {
    apply(next);
  });
  return (node) => {
    el = node;
  };
}

/**
 * Print / Sort / (Type) / Rarity / Set selects.
 *
 * The print select is the page's game's own: `printOptions`, `printValue`,
 * `onPrint` and `printLabel` come from print-config.js, so a Yu-Gi-Oh! toolbar
 * reads "Region: TCG / OCG" and a game with no print editions is passed no
 * `showPrint` at all. Left alone they are Pokémon's, which is what every page
 * that never mentions them (the artist desk) wants.
 */
export default function SearchToolbar(props) {
  const rarities = () => props.rarities || [];
  const sets = () => props.sets || [];
  const printOptions = () => (typeof props.printOptions === 'function' ? props.printOptions() : props.printOptions) || PRINT_LANGS;
  const printValue = () => (typeof props.printValue === 'function' ? props.printValue() : props.printValue) ?? printLang();
  const printLabel = () => props.printLabel || 'Print';
  const printRef = syncSelect(printValue, printOptions);
  const sortRef = syncSelect(() => props.sort);
  const typeRef = syncSelect(() => props.type ?? 'all');
  const rarityRef = syncSelect(() => props.rarity, rarities);
  const setRef = syncSelect(() => props.setName, sets);
  const showPokedex = () => props.showPokedex !== false;
  return (
    <div class="toolbar-right">
      <Show when={props.showPrint}>
        <label class="sort">
          <FieldLabel compact={props.compact}>{printLabel()}</FieldLabel>
          <select
            aria-label={`Card ${printLabel().toLowerCase()}`}
            ref={printRef}
            onChange={(event) => (props.onPrint || setPrintLang)(event.target.value)}
          >
            <For each={printOptions()}>{(item) => <option value={item.code}>{item.label}</option>}</For>
          </select>
        </label>
      </Show>
      <label class="sort">
        <FieldLabel compact={props.compact}>Sort</FieldLabel>
        <select ref={sortRef} onChange={(event) => props.onSort(event.target.value)}>
          <option value="match">Best match</option>
          <Show when={showPokedex()}><option value="pokedex">Pokédex</option></Show>
          <option value="price-asc">Price: low</option>
          <option value="price-desc">Price: high</option>
          <Show when={props.showMovers}><option value="movers">Biggest price change</option></Show>
          <option value="name">Name</option>
        </select>
      </label>
      <Show when={typeof props.onType === 'function'}>
        <label class="sort">
          <FieldLabel compact={props.compact}>Type</FieldLabel>
          <select ref={typeRef} onChange={(event) => props.onType(event.target.value)}>
            <option value="all">All types</option>
            <option value="singles">Singles</option>
            <option value="sealed">Sealed</option>
          </select>
        </label>
      </Show>
      <label class="sort">
        <FieldLabel compact={props.compact}>Rarity</FieldLabel>
        <select ref={rarityRef} onChange={(event) => props.onRarity(event.target.value)}>
          <option value="">All rarities</option>
          <For each={rarities()}>{(value) => <option value={value}>{value}</option>}</For>
        </select>
      </label>
      <label class="sort">
        <FieldLabel compact={props.compact}>Expansion</FieldLabel>
        <select ref={setRef} onChange={(event) => props.onSet(event.target.value)}>
          <option value="">All expansions</option>
          <For each={sets()}>{(value) => <option value={value}>{value}</option>}</For>
        </select>
      </label>
      <Show when={props.filtersOn}>
        <button class="linkish" type="button" onClick={() => props.onClear()}>
          Clear
        </button>
      </Show>
    </div>
  );
}
