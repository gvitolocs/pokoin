import { For, Show } from 'solid-js';
import { comparePrice, comparePriceHint } from '@market/decklist-commerce.js';
import { formatSellerPrice } from '@market/seller-currency.js';
import mascotUrl from '@market/assets/pokoin-mascot@8x.png';

const time = (value) => {
  const at = new Date(value);
  return Number.isNaN(at.getTime()) ? '' : at.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
};

/**
 * The price to compare with, as a button that takes it over: a mark for where
 * it comes from, and the details on hover, focus or tap.
 */
export default function SellPriceSource(props) {
  const price = () => comparePrice(props.row);
  const lines = () => comparePriceHint(props.row, { time });
  const same = () => props.row.pricePkn === price().pkn;
  return (
    <Show when={price().source}>
      <span class="sell-source" data-source={price().source} data-standing={props.row.pricePkn <= price().pkn ? 'at' : 'above'}>
        <button type="button" disabled={props.disabled} aria-pressed={same() ? 'true' : 'false'} aria-label={`${lines().join('. ')}: ${formatSellerPrice(price().pkn, props.currency)}`} onClick={() => props.onUse(price().pkn)}>
          <Show when={price().source === 'pokoin'} fallback={<b>{price().source === 'cardtrader' ? 'CT' : 'Ref'}</b>}>
            <img src={mascotUrl} alt="" width="17" height="16" />
          </Show>
          {formatSellerPrice(price().pkn, props.currency)}
        </button>
        <span class="sell-source-hint" aria-hidden="true"><For each={lines()}>{(line) => <span>{line}</span>}</For></span>
      </span>
    </Show>
  );
}
