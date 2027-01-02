import { createMemo, createSignal, For, Match, onSettled, Show, Switch } from 'solid-js';
import { useNavigate } from '@solidjs/router';
import { getJson } from '@market/api.js';
import { basketSellerOf, listingStub } from '@market/basket-format.js';
import { cartAddable } from '@market/cart-offer.js';
import { cartImageFor } from '@market/cart-image.js';
import { cartItemFromOffer } from '@market/cart-rows.js';
import { runPool } from '@market/cart-rails-core.js';
import { conditionShort, listingLanguageCode } from '@market/listing-meta.js';
import { localAndPknFromPkn } from '@market/pkn.js';
import { basketLines, basketTotalPkn, copiesBought, lineState } from '@market/tool-basket.js';
import '@market/tool-basket.css';
import AuthStage from '../components/auth/AuthStage.jsx';
import { Said } from '../components/auth/ask.jsx';
import AuthIcon from '../components/auth/icons.jsx';
import { noindexPage } from '../components/auth/noindex.js';
import { buyerCurrency } from '../stores/buyer.js';
import { addCartItem } from '../stores/cart.js';
import { basketPreview } from './tool-preview.js';

const NOT_SALE = 'No longer for sale';
const WAITING = 'Checking…';
const NOTHING = 'Nothing in this link could be read as a Pokoin listing.';

const notRead = (count) => `${count} ${count === 1 ? 'line' : 'lines'} could not be read`;
const cardPage = (count) => `${count} ${count === 1 ? 'card is sold on its card page' : 'cards are sold on their card page'}`;

/** What the line holds today, and how much of it the cart could take. */
function readRow(line, read) {
  if (!read) return { ...line, offer: null, state: 'wait', bought: 0 };
  if (read.error) return { ...line, offer: null, state: 'unread', bought: 0 };
  const offer = read.offer || null;
  // A copy the cart cannot take by id (a CardTrader live offer, a reserve row) is as good as gone here.
  const state = offer && cartAddable(offer) ? lineState(offer, line.copies) : 'gone';
  return { ...line, offer, state, bought: state === 'ok' || state === 'few' ? copiesBought(offer, line.copies) : 0 };
}

function Line(props) {
  const row = createMemo(() => readRow(props.line, props.read()));
  const unit = createMemo(() => localAndPknFromPkn(Number(row().offer?.pricePkn) || 0, props.currency));
  const whole = createMemo(() => localAndPknFromPkn((Number(row().offer?.pricePkn) || 0) * row().bought, props.currency));
  const picture = createMemo(() => (row().offer ? cartImageFor(listingStub(row().offer), row().offer) : ''));
  const words = () => {
    const say = row();
    if (say.state === 'few') return `Only ${say.offer.quantityAvailable} of ${say.copies} left`;
    if (say.state === 'unread') return 'Could not be checked';
    if (say.state === 'wait') return WAITING;
    return NOT_SALE;
  };
  return (
    <li class={['as-line', `is-${row().state}`]}>
      <Show when={picture()} fallback={<span class="as-nopic"><AuthIcon name="cart" /></span>}>
        {(src) => <img class="as-lpic" src={src()} alt="" width={56} height={78} loading="lazy" decoding="async" />}
      </Show>
      <div class="as-lwhat">
        <b>{row().offer?.cardName || 'A card'}</b>
        <Show when={row().offer?.setName}><span>{row().offer.setName}</span></Show>
        <Show when={row().offer}>
          <span>{[conditionShort(row().offer.condition), listingLanguageCode(row().offer.language), basketSellerOf(row().offer)].filter(Boolean).join(' · ')}</span>
        </Show>
        <Show when={row().state !== 'ok'}><em>{words()}</em></Show>
      </div>
      <div class="as-lmoney">
        <Show when={row().offer} fallback={<span>{row().copies} {row().copies === 1 ? 'copy' : 'copies'}</span>}>
          <span>{unit().local}<i>{row().copies === 1 ? 'each' : `× ${row().copies}`}</i></span>
          <Show when={row().bought}>
            <b>{whole().local}</b>
            <Show when={row().bought < row().copies}><em class="as-lpart">{row().bought} of {row().copies}</em></Show>
          </Show>
        </Show>
        <button type="button" class="as-lout" onClick={() => props.onOut(row().id)} aria-label={`Take out ${row().offer?.cardName || 'this card'}`}>Take out</button>
      </div>
    </li>
  );
}

/**
 * /app/basket, the link an agent or the CLI hands over instead of buying: `#<listing id>x<copies>,…`. Opening it adds
 * nothing; the person sees what is still for sale, can take lines out, and puts the rest in the cart themselves.
 */
export default function AppBasket() {
  const preview = import.meta.env.DEV ? basketPreview(window.location.search) : null;
  const navigate = useNavigate();
  const basket = basketLines(preview ? preview.fragment : window.location.hash);
  const [found, setFound] = createSignal(preview ? preview.found : {});
  const [reading, setReading] = createSignal(!preview && basket.lines.length > 0);
  const [out, setOut] = createSignal([]);
  const currency = () => buyerCurrency() || 'EUR';
  document.title = 'A basket for you to check · Pokoin';

  onSettled(() => {
    const undo = noindexPage();
    if (!reading()) return undo;
    let stop = false;
    void runPool(basket.lines, 4, async (line) => {
      const read = await getJson(`/api/marketplace-listings?id=${encodeURIComponent(line.id)}`, { cache: 'no-store' })
        .then((body) => ({ offer: body?.listings?.[0] || null }))
        .catch(() => ({ error: true }));
      if (!stop) setFound((prev) => ({ ...prev, [line.id]: read }));
    }).then(() => {
      if (!stop) setReading(false);
    });
    return () => {
      stop = true;
      undo();
    };
  });

  const kept = createMemo(() => basket.lines.filter((line) => !out().includes(line.id)));
  const rows = createMemo(() => kept().map((line) => readRow(line, found()[line.id])));
  const going = createMemo(() => rows().filter((row) => row.bought > 0));
  const copies = createMemo(() => going().reduce((sum, row) => sum + row.bought, 0));
  const total = createMemo(() => localAndPknFromPkn(basketTotalPkn(going().map((row) => ({ offer: row.offer, copies: row.bought }))), currency()));

  function addAll() {
    for (const row of going()) addCartItem({ ...cartItemFromOffer(listingStub(row.offer), row.offer), qty: row.bought });
    navigate('/cart');
  }

  return (
    <AuthStage>
      <div class="as-form as-basket">
        <Switch>
          <Match when={!basket.lines.length}>
            <Said state="empty" icon="cart" title="A basket for you to check" text={basket.onCardPage ? cardPage(basket.onCardPage) : NOTHING} />
          </Match>
          <Match when={true}>
            <h1>A basket for you to check</h1>
            <p class="as-small">
              {kept().length} {kept().length === 1 ? 'line' : 'lines'}
              <Show when={basket.unread}> · {notRead(basket.unread)}</Show>
              <Show when={basket.onCardPage}> · {cardPage(basket.onCardPage)}</Show>
            </p>
            <ul class="as-lines">
              <For each={kept()}>
                {(line) => <Line line={line} read={() => found()[line.id]} currency={currency()} onOut={(id) => setOut((prev) => [...prev, id])} />}
              </For>
            </ul>
            <div class="as-sum">
              <p><span>Total</span><b>{total().local || '—'}</b><i>{total().pkn}</i></p>
              <Show when={reading() || going().length !== kept().length}>
                <p class="as-small">
                  {reading() ? WAITING : `${copies()} ${copies() === 1 ? 'copy' : 'copies'} can go in your cart now.`}
                </p>
              </Show>
              <button class="as-go as-wide" type="button" aria-label="Add to cart" disabled={!going().length || reading()} onClick={addAll}>
                <Show when={reading()} fallback={<span>Add to cart</span>}>
                  <span class="as-dots"><i style={{ '--k': 0 }} /><i style={{ '--k': 1 }} /><i style={{ '--k': 2 }} /></span>
                </Show>
              </button>
              <p class="as-small">Nothing is added until you press it.</p>
            </div>
          </Match>
        </Switch>
      </div>
    </AuthStage>
  );
}
