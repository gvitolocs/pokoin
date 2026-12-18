import { createEffect, createMemo, createSignal, For, Show } from 'solid-js';
import { useSearchParams } from '@solidjs/router';
import { fetchSoldHistory } from '@market/api.js';
import { watchOrders } from '@market/order-rows.js';
import {
  computeTaxLedger,
  ledgerToCsv,
  readSellerExpenses,
  saveSellerExpenses,
} from '@market/seller-power-tools.js';
import '@market/power-tools.css';
import { Alert, EmptyDesk } from '../components/Desk.jsx';
import { PtBarsSkeleton, PtTableSkeleton } from '../components/PtSkeleton.jsx';
import SignedIn from '../components/SignedIn.jsx';
import StockNav from '../components/StockNav.jsx';
import { authUid, getBearer } from '../stores/auth.js';
import { allowMypokoinPreview, MYPOKOIN_PREVIEW_BANNER, previewBought, previewSales } from './mypokoin-preview.js';

function eur(n) {
  return `€${Number(n || 0).toLocaleString('en-US', { minimumFractionDigits: 2, maximumFractionDigits: 2 })}`;
}

const PREVIEW_EXPENSES = [
  { id: 'pe-1', date: '2026-11-04', vendor: 'Nordic TCG Wholesale', category: 'inventory', invoiceRef: 'INV-2026-412', amountEur: 420 },
  { id: 'pe-2', date: '2026-12-01', vendor: 'Toploaders & Mailers EU', category: 'shipping_supplies', invoiceRef: 'SUP-991', amountEur: 48.5 },
];

function PurchasesTaxDesk(props) {
  const uid = () => String(authUid() || '');
  const [sales, setSales] = createSignal([]);
  const [bought, setBought] = createSignal([]);
  const [loadingSales, setLoadingSales] = createSignal(!props.preview);
  const [loadingBought, setLoadingBought] = createSignal(!props.preview);
  const loading = () => loadingSales() || loadingBought();
  const [expenses, setExpenses] = createSignal(readSellerExpenses());
  const [year, setYear] = createSignal('2026');
  const [scheme, setScheme] = createSignal('margin');
  const [vatRate, setVatRate] = createSignal(25);
  const [error, setError] = createSignal('');
  const [notice, setNotice] = createSignal('');

  // Add purchase / expense form
  const [expDate, setExpDate] = createSignal(new Date().toISOString().slice(0, 10));
  const [expVendor, setExpVendor] = createSignal('');
  const [expCategory, setExpCategory] = createSignal('inventory');
  const [expRef, setExpRef] = createSignal('');
  const [expAmount, setExpAmount] = createSignal('');

  createEffect(
    () => (props.preview ? 'preview' : uid()),
    (id) => {
      if (id === 'preview') {
        setSales([
          ...previewSales(),
          { id: 'ps-1', createdAt: '2026-10-14', status: 'completed', totalEur: 310, feeEur: 15.5, buyerName: 'CardTrader EU', source: 'CardTrader' },
          { id: 'ps-2', createdAt: '2026-11-22', status: 'completed', totalEur: 540, feeEur: 27, buyerName: 'Pokoin Buyer', source: 'Pokoin' },
          { id: 'ps-3', createdAt: '2026-12-10', status: 'completed', totalEur: 690, feeEur: 34.5, buyerName: 'CardTrader Zero', source: 'CardTrader' },
        ]);
        setBought(previewBought());
        if (!readSellerExpenses().length) setExpenses(PREVIEW_EXPENSES);
        setLoadingSales(false);
        setLoadingBought(false);
        return undefined;
      }
      if (!id) return undefined;
      let cancelled = false;
      setLoadingSales(true);
      setLoadingBought(true);
      getBearer()
        .then((token) => fetchSoldHistory(token))
        .then((res) => {
          if (cancelled) return;
          const list = Array.isArray(res) ? res : (Array.isArray(res?.sales) ? res.sales : (Array.isArray(res?.orders) ? res.orders : []));
          setSales(list);
        })
        .catch((err) => {
          if (!cancelled) setError(err.message || 'Could not load sales for tax ledger.');
        })
        .finally(() => {
          if (!cancelled) setLoadingSales(false);
        });
      const stopBought = watchOrders(id, 'uid', {
        onRows: (list) => {
          if (cancelled) return;
          setBought(Array.isArray(list) ? list : []);
          setLoadingBought(false);
        },
        onError: () => {
          if (!cancelled) setLoadingBought(false);
        },
      });
      return () => {
        cancelled = true;
        if (typeof stopBought === 'function') stopBought();
      };
    },
  );

  const ledger = createMemo(() => computeTaxLedger({
    sales: sales(),
    bought: bought(),
    expenses: expenses(),
    year: year(),
    scheme: scheme(),
    vatRatePct: vatRate(),
  }));

  const maxMonthBar = createMemo(() => {
    let m = 1;
    for (const row of ledger().months) {
      if (row.revenue > m) m = row.revenue;
      if (row.cogs > m) m = row.cogs;
    }
    return m;
  });

  function addExpense(event) {
    event.preventDefault();
    const vendor = expVendor().trim();
    const amountEur = Number(expAmount());
    if (!vendor || !(amountEur > 0)) {
      setError('Enter a vendor name and positive EUR amount.');
      return;
    }
    setError('');
    const entry = {
      id: `exp-${Date.now()}`,
      date: expDate() || new Date().toISOString().slice(0, 10),
      vendor,
      category: expCategory(),
      invoiceRef: expRef().trim(),
      amountEur,
    };
    const next = [entry, ...expenses()];
    setExpenses(next);
    if (!props.preview) saveSellerExpenses(next);
    setExpVendor('');
    setExpRef('');
    setExpAmount('');
    setNotice(`Recorded ${eur(amountEur)} from ${vendor}.`);
  }

  function removeExpense(id) {
    const next = expenses().filter((e) => e.id !== id);
    setExpenses(next);
    if (!props.preview) saveSellerExpenses(next);
  }

  function downloadCsv() {
    const csv = ledgerToCsv(ledger().ledgerRows);
    const blob = new Blob([csv], { type: 'text/csv;charset=utf-8;' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `pokoin-tax-ledger-${year()}-${scheme()}.csv`;
    a.click();
    URL.revokeObjectURL(url);
    setNotice(`Exported ${ledger().ledgerRows.length} transactions to CSV.`);
  }

  return (
    <div class="page desk pt-page">
      <Show when={props.preview}>
        <p class="scan-preview-banner" role="status">{MYPOKOIN_PREVIEW_BANNER}</p>
      </Show>
      <StockNav
        title="Purchases & Tax"
        lede="Track acquisition cost basis, switch between EU Margin Taxation Scheme and Standard VAT, and export accountant-ready ledgers."
      >
        <button type="button" class="btn ghost pt-no-print" onClick={() => window.print()}>Print / PDF Statement</button>
        <button type="button" class="btn pt-no-print" onClick={downloadCsv}>Export Tax CSV</button>
      </StockNav>

      <Alert>{error()}</Alert>
      <Show when={notice()}>
        <div class="pt-note-ok" role="status">{notice()}</div>
      </Show>

      <section class="pt-card pt-no-print">
        <div class="pt-controls">
          <div class="pt-field">
            <label for="tx-year">Tax Period</label>
            <select id="tx-year" class="pt-select" value={year()} onChange={(e) => setYear(e.currentTarget.value)}>
              <option value="2026">2026</option>
              <option value="2025">2025</option>
              <option value="all">All time</option>
            </select>
          </div>
          <div class="pt-field is-grow">
            <label for="tx-scheme">Taxation Scheme</label>
            <select id="tx-scheme" class="pt-select" value={scheme()} onChange={(e) => setScheme(e.currentTarget.value)}>
              <option value="margin">Margin Taxation Scheme (EU Collectibles — VAT on profit margin)</option>
              <option value="standard">Standard VAT (VAT on gross turnover)</option>
            </select>
          </div>
          <div class="pt-field">
            <label for="tx-vat">VAT Rate %</label>
            <input id="tx-vat" class="pt-input" type="number" min="0" max="50" value={vatRate()} onInput={(e) => setVatRate(Number(e.currentTarget.value) || 0)} />
          </div>
        </div>
      </section>

      <div class="pt-summary">
        <div class="pt-stat is-gold">
          <strong>
            <Show when={!loading()} fallback={<span class="pt-skel pt-skel-val" aria-hidden="true" />}>
              {eur(ledger().grossRevenue)}
            </Show>
          </strong>
          <span>Gross Sales ({loading() ? '—' : ledger().salesCount})</span>
          <small>
            <Show when={!loading()} fallback={<span class="pt-skel pt-skel-sub" aria-hidden="true" />}>
              {ledger().refunds > 0 ? `Refunds: ${eur(ledger().refunds)}` : 'Refunds: €0.00'}
            </Show>
          </small>
        </div>
        <div class="pt-stat">
          <strong>
            <Show when={!loading()} fallback={<span class="pt-skel pt-skel-val" aria-hidden="true" />}>
              {eur(ledger().totalCogs)}
            </Show>
          </strong>
          <span>Inventory COGS</span>
          <small>
            <Show when={!loading()} fallback={<span class="pt-skel pt-skel-sub" aria-hidden="true" />}>
              Pokoin buys {eur(ledger().boughtCogs)} · Logged {eur(ledger().manualCogs)}
            </Show>
          </small>
        </div>
        <div class="pt-stat is-warn">
          <strong>
            <Show when={!loading()} fallback={<span class="pt-skel pt-skel-val" aria-hidden="true" />}>
              {eur(ledger().estimatedVat)}
            </Show>
          </strong>
          <span>Est. VAT ({vatRate()}% {scheme()})</span>
          <small>
            <Show when={!loading()} fallback={<span class="pt-skel pt-skel-sub" aria-hidden="true" />}>
              Taxable base: {eur(ledger().taxableBase)}
            </Show>
          </small>
        </div>
        <div class={['pt-stat', loading() ? '' : (ledger().netAfterVat >= 0 ? 'is-ok' : 'is-bad')]}>
          <strong>
            <Show when={!loading()} fallback={<span class="pt-skel pt-skel-val" aria-hidden="true" />}>
              {eur(ledger().netAfterVat)}
            </Show>
          </strong>
          <span>Net Realized Profit</span>
          <small>
            <Show when={!loading()} fallback={<span class="pt-skel pt-skel-sub" aria-hidden="true" />}>
              Pre-VAT margin {ledger().marginPct.toFixed(1)}% · Fees {eur(ledger().feesAndShipping)}
            </Show>
          </small>
        </div>
      </div>

      <section class="pt-card">
        <div class="pt-card-head">
          <div>
            <h2>Monthly Revenue vs Purchases / COGS</h2>
            <p>Gold = Gross Sales · Blue = Inventory Purchases &amp; Expenses</p>
          </div>
        </div>
        <Show
          when={!loading()}
          fallback={<PtBarsSkeleton />}
        >
          <Show
            when={ledger().months.length > 0}
            fallback={<div class="pt-bars-empty">No monthly sales or purchase activity in this period yet.</div>}
          >
            <div class="pt-bars" role="img" aria-label="Monthly sales vs cost of goods bar chart">
              <For each={ledger().months}>
                {(m) => (
                  <div class="pt-bar-col" title={`${m.month}: Sales ${eur(m.revenue)} · COGS ${eur(m.cogs)} · Net ${eur(m.net)}`}>
                    <div class="pt-bar-pair">
                      <div class="pt-bar-rev" style={{ height: `${Math.max(4, Math.round((m.revenue / maxMonthBar()) * 100))}px` }} />
                      <div class="pt-bar-cogs" style={{ height: `${Math.max(4, Math.round((m.cogs / maxMonthBar()) * 100))}px` }} />
                    </div>
                    <span class="pt-bar-lbl">{m.month}</span>
                  </div>
                )}
              </For>
            </div>
          </Show>
        </Show>
      </section>

      <section class="pt-card pt-no-print">
        <div class="pt-card-head">
          <div>
            <h2>Record Off-Platform Purchase or Shop Expense</h2>
            <p>Add collection buyouts, sealed cases, or shipping supplies to keep your Margin Scheme cost basis accurate.</p>
          </div>
        </div>
        <form class="pt-controls" onSubmit={addExpense}>
          <div class="pt-field">
            <label for="ex-date">Date</label>
            <input id="ex-date" class="pt-input" type="date" value={expDate()} onInput={(e) => setExpDate(e.currentTarget.value)} />
          </div>
          <div class="pt-field is-grow">
            <label for="ex-vendor">Seller / Supplier</label>
            <input id="ex-vendor" class="pt-input" placeholder="e.g. Local collection buyout / LGS" value={expVendor()} onInput={(e) => setExpVendor(e.currentTarget.value)} />
          </div>
          <div class="pt-field">
            <label for="ex-cat">Category</label>
            <select id="ex-cat" class="pt-select" value={expCategory()} onChange={(e) => setExpCategory(e.currentTarget.value)}>
              <option value="inventory">Singles / Inventory (COGS)</option>
              <option value="collection">Collection Buyout (COGS)</option>
              <option value="sealed">Sealed Product (COGS)</option>
              <option value="shipping_supplies">Shipping &amp; Supplies</option>
              <option value="software">Software &amp; Tools</option>
            </select>
          </div>
          <div class="pt-field">
            <label for="ex-ref">Invoice / Ref</label>
            <input id="ex-ref" class="pt-input" placeholder="INV-001" value={expRef()} onInput={(e) => setExpRef(e.currentTarget.value)} />
          </div>
          <div class="pt-field">
            <label for="ex-amt">Amount (EUR)</label>
            <input id="ex-amt" class="pt-input" type="number" step="0.01" min="0.01" placeholder="125.00" value={expAmount()} onInput={(e) => setExpAmount(e.currentTarget.value)} />
          </div>
          <button type="submit" class="btn">Add entry</button>
        </form>

        <Show when={expenses().length > 0}>
          <div class="pt-table-wrap">
            <table class="pt-table">
              <thead>
                <tr>
                  <th>Date</th>
                  <th>Supplier</th>
                  <th>Category</th>
                  <th>Ref</th>
                  <th>Amount</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                <For each={expenses()}>
                  {(e) => (
                    <tr>
                      <td class="pt-mono">{e.date}</td>
                      <td class="pt-card-title">{e.vendor}</td>
                      <td><span class="pt-pill">{e.category}</span></td>
                      <td class="pt-mono">{e.invoiceRef || '—'}</td>
                      <td class="pt-num">{eur(e.amountEur)}</td>
                      <td>
                        <button type="button" class="btn ghost" onClick={() => removeExpense(e.id)}>Remove</button>
                      </td>
                    </tr>
                  )}
                </For>
              </tbody>
            </table>
          </div>
        </Show>
      </section>

      <section class="pt-card">
        <div class="pt-card-head">
          <div>
            <h2>Unified Tax &amp; Accounting Ledger</h2>
            <p>{ledger().ledgerRows.length} transactions in {year() === 'all' ? 'all periods' : year()} ready for CSV export.</p>
          </div>
        </div>
        <Show
          when={!loading() && ledger().ledgerRows.length > 0}
          fallback={(
            <Show when={!loading()} fallback={<PtTableSkeleton cols={6} rows={6} label="Loading tax ledger" />}>
              <EmptyDesk title="No transactions in this period" lede="Record a purchase above or switch the tax year filter." />
            </Show>
          )}
        >
          <div class="pt-table-wrap">
            <table class="pt-table">
              <thead>
                <tr>
                  <th>Date</th>
                  <th>Type</th>
                  <th>Counterparty</th>
                  <th>Category</th>
                  <th>Amount</th>
                  <th>Fees</th>
                </tr>
              </thead>
              <tbody>
                <For each={ledger().ledgerRows.slice(0, 200)}>
                  {(r) => (
                    <tr>
                      <td class="pt-mono">{r.date || '—'}</td>
                      <td>
                        <span class={['pt-pill', r.type === 'Sale' ? 'is-ok' : (r.type === 'Refund' ? 'is-bad' : 'is-cyan')]}>
                          {r.type}
                        </span>
                      </td>
                      <td class="pt-card-title">{r.party}</td>
                      <td class="pt-card-sub">{r.category}</td>
                      <td class="pt-num" style={{ color: r.amount >= 0 ? '#3ecf8e' : '#f8fafc' }}>
                        {r.amount >= 0 ? `+${eur(r.amount)}` : eur(r.amount)}
                      </td>
                      <td class="pt-num">{r.fee > 0 ? eur(r.fee) : '—'}</td>
                    </tr>
                  )}
                </For>
              </tbody>
            </table>
          </div>
        </Show>
      </section>
    </div>
  );
}

export default function PurchasesTax() {
  const [params] = useSearchParams();
  const preview = () => allowMypokoinPreview(params);
  return (
    <Show when={preview()} fallback={<SignedIn early from="/mypokoin/tax"><PurchasesTaxDesk /></SignedIn>}>
      <PurchasesTaxDesk preview />
    </Show>
  );
}
