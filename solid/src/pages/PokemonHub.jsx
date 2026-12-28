import { createEffect, createMemo, createSignal, For, Match, onSettled, Repeat, Show, Switch, untrack } from 'solid-js';
import { useLocation, useParams } from '@solidjs/router';
import { fetchSpeciesCards, peekSpeciesCards } from '@market/api.js';
import { pokedexNumber } from '@market/pokedex.js';
import { pokemonGenerations, pokemonHref, speciesFromSlug } from '@market/pokemon-hubs.js';
import { filterSearchCards, searchRarity, searchSet, uniqueSearchOptions } from '@market/search-filters.js';
import { pokemonSeoTitle } from '@market/seo.js';
import CardSelectGrid from '../components/CardSelectGrid.jsx';
import CardTile from '../components/CardTile.jsx';
import { SkeletonTile } from '../components/Carousel.jsx';
import { Alert, EmptyDesk, PageHead } from '../components/Desk.jsx';
import SeoCrumbs from '../components/desk/SeoCrumbs.jsx';
import SearchToolbar from '../components/SearchToolbar.jsx';
import SeoHead from '../components/SeoHead.jsx';
import { gameHref } from '@market/game.js';
import { rememberView, restoredView } from '../lib/scroll-restore.js';
import {
  SPECIES_DEFAULTS,
  speciesFiltersOn,
  speciesOffersMovers,
  speciesPrintFilter,
  speciesSortNote,
} from './species-filters.js';

const dex = (n) => `#${String(n).padStart(4, '0')}`;

function PokemonIndex(props) {
  const gens = pokemonGenerations();
  return (
    <div class="page desk hub-page">
      <SeoHead
        title={pokemonSeoTitle('')}
        description="Browse Pokémon TCG cards by species, from Bulbasaur to Pecharunt. Open a Pokémon to compare printings, sets, languages, and listings."
        canonical={`/marketplace/${props.lang}/pokemon`}
      />
      <SeoCrumbs items={[
        { name: 'Marketplace', href: '/marketplace' },
        { name: 'Pokémon' },
      ]} />
      <PageHead kicker="Catalog" title="Pokémon" />
      <For each={gens}>
        {(gen) => (
          <section class="hub-index-block">
            <h2>Generation {gen.id} · {gen.title}</h2>
            <ol class="hub-index">
              <For each={gen.rows}>
                {(row) => (
                  <li>
                    <a href={gameHref(pokemonHref(row.slug, props.lang))}>
                      <span class="hub-dex">{dex(row.n)}</span>
                      {row.name}
                    </a>
                  </li>
                )}
              </For>
            </ol>
          </section>
        )}
      </For>
    </div>
  );
}

/** Every single of one species (the National Dex number's own list), in Pokédex order. */
function SpeciesCards(props) {
  const species = untrack(() => props.species);
  const lang = untrack(() => props.lang);
  const location = useLocation();
  const href = untrack(() => `${location.pathname}${location.search}`);
  const restored = restoredView(href);
  const restoredHere = restored?.slug === species.slug ? restored : null;
  // Plain rows (one load): the Pokédex sort reads many fields of every card,
  // which a store would track one by one.
  const cachedRows = peekSpeciesCards(species.n, { lang });
  const [cards, setCards] = createSignal(
    cachedRows ? cachedRows.filter((card) => pokedexNumber(card) === species.n) : null,
  );
  const [error, setError] = createSignal('');
  const [query, setQuery] = createSignal(String(restoredHere?.query || ''));
  const [type, setType] = createSignal(restoredHere?.type || SPECIES_DEFAULTS.type);
  const [rarity, setRarity] = createSignal(String(restoredHere?.rarity || ''));
  const [setName, setSetName] = createSignal(String(restoredHere?.setName || ''));
  const [sort, setSort] = createSignal(restoredHere?.sort || SPECIES_DEFAULTS.sort);
  const [print, setPrint] = createSignal(restoredHere?.print || SPECIES_DEFAULTS.print);
  const ready = () => cards() != null;
  let disposed = false;
  if (!cachedRows) {
    fetchSpeciesCards(species.n, { name: species.name, lang })
      .then((rows) => {
        if (disposed) return;
        setCards(() => rows.filter((card) => pokedexNumber(card) === species.n));
        setError('');
      })
      .catch((err) => {
        if (!disposed) setError(err.message || 'Pokémon cards failed.');
      });
  }
  onSettled(() => () => {
    disposed = true;
  });
  createEffect(
    () => ({
      slug: species.slug,
      query: query(),
      type: type(),
      rarity: rarity(),
      setName: setName(),
      sort: sort(),
      print: print(),
    }),
    (view) => {
      rememberView(href, view);
    },
  );
  // The whole species arrives in one read, so every control filters and sorts
  // the complete list on this client, exactly like the artist desk.
  const regionCards = createMemo(() => filterSearchCards(cards() || [], { print: speciesPrintFilter(print()) }));
  const rarities = createMemo(() => uniqueSearchOptions(regionCards(), searchRarity));
  const sets = createMemo(() => uniqueSearchOptions(regionCards(), searchSet));
  const shown = createMemo(() => filterSearchCards(cards() || [], {
    type: type(),
    rarity: rarity(),
    set: setName(),
    sort: sort(),
    query: query(),
    print: speciesPrintFilter(print()),
  }));
  const filtersOn = () => speciesFiltersOn({
    type: type(),
    rarity: rarity(),
    setName: setName(),
    sort: sort(),
    print: print(),
    query: query(),
  });
  const offersMovers = createMemo(() => speciesOffersMovers(cards()));

  function clearFilters() {
    setQuery(SPECIES_DEFAULTS.query);
    setType(SPECIES_DEFAULTS.type);
    setRarity(SPECIES_DEFAULTS.rarity);
    setSetName(SPECIES_DEFAULTS.setName);
    setSort(SPECIES_DEFAULTS.sort);
    setPrint(SPECIES_DEFAULTS.print);
  }

  // The print options are picked from this region's rows, like the artist desk.
  function changePrint(code) {
    setPrint(code);
    setRarity('');
    setSetName('');
  }

  return (
    <div class="page desk hub-page">
      <SeoHead
        title={pokemonSeoTitle(species.name)}
        description={`Browse every ${species.name} Pokémon TCG card, from Base Set to the latest expansions. Compare versions, languages, prices and cards currently available for sale.`}
        canonical={pokemonHref(species.slug, lang)}
      />
      <SeoCrumbs items={[
        { name: 'Marketplace', href: '/marketplace' },
        { name: 'Pokémon', href: `/marketplace/${lang}/pokemon` },
        { name: species.name },
      ]} />
      <PageHead kicker={dex(species.n)} title={species.name} />
      <form
        class="set-browse"
        onSubmit={(event) => event.preventDefault()}
        aria-label="Search and filter this Pokémon"
      >
        <div class="set-browse-bar">
          <label class="set-search">
            <span class="sr-only">Search this Pokémon</span>
            <input
              type="search"
              value={query()}
              onInput={(event) => setQuery(event.currentTarget.value)}
              placeholder="Search this Pokémon…"
              autocomplete="off"
              enterkeyhint="search"
            />
            <span class="set-search-go" aria-hidden="true">
              <svg viewBox="0 0 20 20">
                <circle cx="8.5" cy="8.5" r="5.2" fill="none" stroke="currentColor" stroke-width="1.8" />
                <path d="M12.4 12.4 17 17" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" />
              </svg>
            </span>
          </label>
          <SearchToolbar
            compact
            sort={sort()}
            onSort={setSort}
            type={type()}
            onType={setType}
            rarity={rarity()}
            onRarity={setRarity}
            rarities={rarities()}
            setName={setName()}
            onSet={setSetName}
            sets={sets()}
            filtersOn={filtersOn()}
            onClear={clearFilters}
            showPrint
            printValue={print}
            onPrint={changePrint}
            showMovers={offersMovers()}
          />
        </div>
        <p class="result-count">
          <Switch fallback={<span class="wait-text">Loading…</span>}>
            <Match when={ready() && filtersOn()}>
              <strong>{shown().length}</strong> matching{speciesSortNote(sort())}
            </Match>
            <Match when={ready()}>
              <strong>{shown().length}</strong> {species.name} cards{speciesSortNote(sort())}
            </Match>
          </Switch>
        </p>
      </form>
      <Alert message={error()} />
      <Show
        when={!(ready() && cards().length && !shown().length)}
        fallback={(
          <EmptyDesk title="No cards match those filters" lede="Clear a filter or try a shorter name or set.">
            <button class="btn" type="button" onClick={clearFilters}>Clear filters</button>
          </EmptyDesk>
        )}
      >
        <Show
          when={!(ready() && !cards().length)}
          fallback={<EmptyDesk title={`No ${species.name} cards yet`} lede="The catalog has not listed leftover printings for this species." />}
        >
          <CardSelectGrid class="grid" cards={ready() ? shown() : []}>
            <Show when={ready()} fallback={<Repeat count={12}>{() => <SkeletonTile />}</Repeat>}>
              <For each={shown()} keyed={(card) => card.id}>
                {(card, index) => <CardTile card={card()} rank={index()} />}
              </For>
            </Show>
          </CardSelectGrid>
        </Show>
      </Show>
    </div>
  );
}

/** /marketplace/:lang/pokemon(/:slug). */
export default function PokemonHub() {
  const params = useParams();
  const lang = () => params.lang || 'en';
  const species = () => (params.slug ? speciesFromSlug(params.slug) : null);
  return (
    <Switch>
      <Match when={!params.slug}><PokemonIndex lang={lang()} /></Match>
      <Match when={!species()}>
        <div class="page desk hub-page">
          <SeoCrumbs items={[
            { name: 'Marketplace', href: '/marketplace' },
            { name: 'Pokémon', href: `/marketplace/${lang()}/pokemon` },
          ]} />
          <EmptyDesk title="Unknown Pokémon" lede="Open the species index and pick a National Dex entry.">
            <a class="btn" href={gameHref(`/marketplace/${lang()}/pokemon`)}>Pokémon</a>
          </EmptyDesk>
        </div>
      </Match>
      <Match when={species() && `${lang()}:${species().slug}`} keyed>
        {(key) => (
          <SpeciesCards
            species={speciesFromSlug(key.slice(key.indexOf(':') + 1))}
            lang={key.slice(0, key.indexOf(':'))}
          />
        )}
      </Match>
    </Switch>
  );
}
