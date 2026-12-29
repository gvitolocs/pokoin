import { Show } from 'solid-js';
import { PRINT_LANGS, flagSrc, setPrintLang } from '@market/locale.js';
import { publicAssetSrc, rarityAssetForName } from '@market/filter-icons.js';
import ExpansionMark from './ExpansionMark.jsx';
import FilterMenu from './FilterMenu.jsx';
import { printLang } from '../stores/locale.js';

function FieldLabel(props) {
  return (
    <Show when={props.compact} fallback={props.children}>
      <span class="sr-only">{props.children}</span>
    </Show>
  );
}

const TYPE_OPTIONS = [
  { value: 'all', label: 'All types', icon: 'layers' },
  { value: 'singles', label: 'Singles', icon: 'card' },
  { value: 'sealed', label: 'Sealed', iconSrc: publicAssetSrc('brand/flex/flex-box.svg') },
];

/**
 * Print / Sort / (Type) / Rarity / Set menus.
 *
 * Each leads with the mark of what it picks — a region flag, a rarity finish, an
 * expansion symbol — which a native `<select>` cannot show, so these are
 * `FilterMenu` listboxes.
 *
 * The print menu is the page's game's own: `printOptions`, `printValue`,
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
  const showPokedex = () => props.showPokedex !== false;
  const printMenu = () => printOptions().map((item) => ({
    value: item.code,
    label: item.label,
    tag: item.tag || (item.flag ? item.flag.toUpperCase() : 'ALL'),
    ...(item.flag
      ? { iconSrc: flagSrc(item.flag), iconClass: 'is-flag' }
      : { icon: 'globe' }),
  }));
  const sortMenu = () => [
    { value: 'match', label: 'Best match', icon: 'sparkle' },
    ...(showPokedex() ? [{ value: 'pokedex', label: 'Pokédex', iconSrc: publicAssetSrc('games/pokemon.svg') }] : []),
    { value: 'price-asc', label: 'Price: low', icon: 'price-asc' },
    { value: 'price-desc', label: 'Price: high', icon: 'price-desc' },
    ...(props.showMovers ? [{ value: 'movers', label: 'Biggest price change', icon: 'movers' }] : []),
    { value: 'name', label: 'Name', icon: 'alpha' },
  ];
  const rarityMenu = () => [
    { value: '', label: 'All rarities', icon: 'sparkle' },
    ...rarities().map((name) => ({ value: name, label: name, iconSrc: rarityAssetForName(name) })),
  ];
  const setMenu = () => [
    { value: '', label: 'All expansions', icon: 'layers' },
    ...sets().map((name) => ({
      value: name,
      label: name,
      renderIcon: () => <span class="filter-menu-exp-mark"><ExpansionMark setName={name} /></span>,
    })),
  ];
  return (
    <div class="toolbar-right">
      <Show when={props.showPrint}>
        <label class="sort">
          <FieldLabel compact={props.compact}>{printLabel()}</FieldLabel>
          <FilterMenu
            name={`Card ${printLabel().toLowerCase()}`}
            value={printValue()}
            options={printMenu()}
            onChange={(code) => (props.onPrint || setPrintLang)(code)}
            active={printValue() !== 'all'}
          />
        </label>
      </Show>
      <label class="sort">
        <FieldLabel compact={props.compact}>Sort</FieldLabel>
        <FilterMenu name="Sort" value={props.sort} options={sortMenu()} onChange={props.onSort} />
      </label>
      <Show when={typeof props.onType === 'function'}>
        <label class="sort">
          <FieldLabel compact={props.compact}>Type</FieldLabel>
          <FilterMenu
            name="Type"
            value={(props.type ?? 'all')}
            options={TYPE_OPTIONS}
            onChange={props.onType}
            active={(props.type ?? 'all') !== 'all'}
          />
        </label>
      </Show>
      <label class="sort">
        <FieldLabel compact={props.compact}>Rarity</FieldLabel>
        <FilterMenu
          name="Rarity"
          value={props.rarity}
          options={rarityMenu()}
          onChange={props.onRarity}
          active={Boolean(props.rarity)}
        />
      </label>
      <label class="sort">
        <FieldLabel compact={props.compact}>Expansion</FieldLabel>
        <FilterMenu
          name="Expansion"
          value={props.setName}
          options={setMenu()}
          onChange={props.onSet}
          active={Boolean(props.setName)}
        />
      </label>
      <Show when={props.filtersOn}>
        <button class="linkish" type="button" onClick={() => props.onClear()}>
          Clear
        </button>
      </Show>
    </div>
  );
}
