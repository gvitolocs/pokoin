import { Show } from 'solid-js';
import { formatFiatFromPkn, formatPkn } from '@market/pkn.js';
import { buyerCurrency, buyerFormat } from '../../stores/buyer.js';
import { formatDeckMoney, formatDeckShortMoney, splitMoneyParts } from './deck-format.js';

/** Format a deck amount with buyer currency rules (never bare PKN for non-PKN buyers). */
export function useDeckMoneyLabel(pkn) {
  const cur = buyerCurrency() || 'EUR';
  return formatDeckMoney(pkn, {
    currency: cur,
    buyerFormatFn: (n) => buyerFormat(n),
    formatFiatFn: formatFiatFromPkn,
    formatPknFn: formatPkn,
  });
}

export function useDeckShortMoney(pkn) {
  const cur = buyerCurrency() || 'EUR';
  return formatDeckShortMoney(pkn, {
    currency: cur,
    formatFiatFn: formatFiatFromPkn,
    formatPknFn: formatPkn,
  });
}

/** Currency-safe deck price display (local amount primary, PKN secondary when applicable). */
export default function DeckMoney(props) {
  const parts = () => splitMoneyParts(useDeckMoneyLabel(props.pkn));
  const compact = () => props.compact === true;
  const label = () => (compact() ? useDeckShortMoney(props.pkn) : parts().main);
  return (
    <span class={['dk-money', props.class]}>
      <strong class="dk-money-main">{label()}</strong>
      <Show when={!compact() && parts().sub}>
        <span class="dk-money-sub">({parts().sub})</span>
      </Show>
    </span>
  );
}
