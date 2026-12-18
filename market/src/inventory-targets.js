export function defaultInventoryTargets() {
  return { pokoin: false, cardtrader: false };
}

export function inventoryTargetsPrefix(counts, { intent = 'list', verb = 'Add' } = {}) {
  const n = Number(counts?.cards ?? counts?.qty ?? 1) || 0;
  const noun = n === 1 ? 'card' : 'cards';
  if (intent === 'collection') {
    return `${verb} ${n} ${noun} to collection`;
  }
  const listOn = intent === 'list' && verb === 'List';
  if (listOn) {
    return `List ${n === 1 ? 'card' : `${n} cards`} on`;
  }
  return `${verb} ${n} ${noun} to`;
}

export function inventoryTargetsLabel(counts, { intent = 'list', targets, verb = 'Add' } = {}) {
  const n = Number(counts?.cards ?? counts?.qty ?? 1) || 0;
  const noun = n === 1 ? 'card' : 'cards';
  if (intent === 'collection') {
    return `${verb} ${n} ${noun} to collection`;
  }
  const pokoin = targets ? targets.pokoin === true : true;
  const cardtrader = targets?.cardtrader === true;
  const listOn = intent === 'list' && verb === 'List';
  if (!pokoin && !cardtrader) {
    return listOn
      ? `Select Pokoin or CardTrader to list ${n === 1 ? 'card' : `${n} cards`}`
      : `Select Pokoin or CardTrader to ${verb.toLowerCase()} ${n} ${noun}`;
  }
  if (pokoin && cardtrader) {
    return listOn
      ? `List ${n === 1 ? 'card' : `${n} cards`} on Pokoin + CardTrader`
      : `${verb} ${n} ${noun} to Pokoin + CardTrader`;
  }
  if (cardtrader && !pokoin) {
    return listOn
      ? `List ${n === 1 ? 'card' : `${n} cards`} on CardTrader`
      : `${verb} ${n} ${noun} to CardTrader`;
  }
  if (listOn) {
    return `List ${n === 1 ? 'card' : `${n} cards`} on Pokoin`;
  }
  return `${verb} ${n} ${noun} to Pokoin`;
}
