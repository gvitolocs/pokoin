/**
 * Safe, zero-eval inline price calculator for seller price boxes.
 * Supports arithmetic (+, -, *, /, x, ×, ÷, parentheses), European decimal
 * commas ("7,59 + 10%"), and calculator-style percentages:
 *   - "7.59 + 10%"  -> 7.59 * 1.10 = 8.349
 *   - "7.59 - 10%"  -> 7.59 * 0.90 = 6.831
 *   - "100 * 15%"   -> 100 * 0.15  = 15
 *   - "100 / 80%"   -> 100 / 0.80  = 125
 *   - "20 + 25% - 10%" -> (20 * 1.25) * 0.90 = 22.5
 */

const EXPR_OP_RE = /[+\-*/×÷xX%()]/;

/** True when the text contains a math operator (not just a plain decimal number). */
export function hasPriceExpression(raw) {
  const s = String(raw ?? '').trim();
  if (!s) return false;
  return EXPR_OP_RE.test(s);
}

function normalizePriceNumber(token) {
  // European decimal comma ("7,59", "1.234,50") vs US thousands ("1,234.50").
  if (/^(\d+|\d{1,3}(\.\d{3})+),\d{1,4}$/.test(token)) {
    return Number(token.replace(/\./g, '').replace(',', '.'));
  }
  return Number(token.replace(/,/g, ''));
}

function tokenizePriceExpression(raw) {
  const cleaned = String(raw ?? '')
    .trim()
    .replace(/[€$£]/g, '')
    .replace(/\b(?:EUR|USD|DKK|PKN)\b/gi, '')
    .replace(/[×xX]/g, '*')
    .replace(/÷/g, '/')
    .replace(/−/g, '-');

  if (!cleaned) return null;

  const tokens = [];
  let i = 0;
  while (i < cleaned.length) {
    const ch = cleaned[i];
    if (/\s/.test(ch)) {
      i += 1;
      continue;
    }
    if (ch === '+' || ch === '-' || ch === '*' || ch === '/' || ch === '%' || ch === '(' || ch === ')') {
      tokens.push({ type: ch });
      i += 1;
      continue;
    }
    if (/[0-9.,]/.test(ch)) {
      let end = i;
      while (end < cleaned.length && /[0-9.,]/.test(cleaned[end])) end += 1;
      const numStr = cleaned.slice(i, end);
      const val = normalizePriceNumber(numStr);
      if (!Number.isFinite(val)) return null;
      tokens.push({ type: 'num', value: val });
      i = end;
      continue;
    }
    return null;
  }
  return tokens;
}

/**
 * Evaluate a seller price expression to a finite positive number, or null if invalid.
 */
export function evaluatePriceExpression(raw) {
  const tokens = tokenizePriceExpression(raw);
  if (!tokens || tokens.length === 0) return null;

  let pos = 0;
  const peek = () => tokens[pos] || null;
  const consume = () => {
    const t = tokens[pos];
    pos += 1;
    return t;
  };

  function parsePrimary() {
    const t = peek();
    if (!t) return null;
    if (t.type === '+') {
      consume();
      return parsePrimary();
    }
    if (t.type === '-') {
      consume();
      const v = parsePrimary();
      if (!v) return null;
      return { value: -v.value, isPercent: v.isPercent };
    }
    if (t.type === '(') {
      consume();
      const inner = parseAddSub();
      if (inner == null) return null;
      if (peek()?.type !== ')') return null;
      consume();
      const isPercent = peek()?.type === '%';
      if (isPercent) consume();
      return { value: inner, isPercent };
    }
    if (t.type === 'num') {
      consume();
      const isPercent = peek()?.type === '%';
      if (isPercent) consume();
      return { value: t.value, isPercent };
    }
    return null;
  }

  function parseMulDiv() {
    let leftNode = parsePrimary();
    if (!leftNode) return null;
    let left = leftNode.isPercent ? leftNode.value / 100 : leftNode.value;
    let isPercent = leftNode.isPercent;
    let hadMulDiv = false;

    while (peek()?.type === '*' || peek()?.type === '/') {
      hadMulDiv = true;
      const op = consume().type;
      const rightNode = parsePrimary();
      if (!rightNode) return null;
      const right = rightNode.isPercent ? rightNode.value / 100 : rightNode.value;
      if (op === '*') {
        left *= right;
      } else {
        if (right === 0) return null;
        left /= right;
      }
      if (!Number.isFinite(left)) return null;
    }

    return {
      value: hadMulDiv ? left : leftNode.value,
      isPercent: hadMulDiv ? false : isPercent,
    };
  }

  function parseAddSub() {
    const first = parseMulDiv();
    if (!first) return null;
    let acc = first.isPercent ? first.value / 100 : first.value;

    while (peek()?.type === '+' || peek()?.type === '-') {
      const op = consume().type;
      const rhs = parseMulDiv();
      if (!rhs) return null;
      if (rhs.isPercent) {
        const factor = op === '+' ? (1 + rhs.value / 100) : (1 - rhs.value / 100);
        acc *= factor;
      } else {
        acc = op === '+' ? acc + rhs.value : acc - rhs.value;
      }
      if (!Number.isFinite(acc)) return null;
    }
    return acc;
  }

  const result = parseAddSub();
  if (result == null || pos !== tokens.length) return null;
  if (!Number.isFinite(result) || result <= 0) return null;
  return result;
}
