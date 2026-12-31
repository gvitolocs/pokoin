import { createEffect, createSignal, For, Show } from 'solid-js';
import GridZoomControl from '../GridZoomControl.jsx';
import { GridIcon, ListIcon, MoreIcon, PinIcon, RefreshIcon, SortIcon, UndoIcon, WarnIcon } from './zero-icons.jsx';

function SortSelect(props) {
  return (
    <label class="zb-sort">
      <SortIcon size={18} />
      <span class="sr-only">Sort by</span>
      <select value={props.value} onChange={(event) => props.onChange(event.target.value)}>
        <For each={props.options}>
          {(option) => <option value={option.id} disabled={option.disabled} selected={option.id === props.value}>{option.label}</option>}
        </For>
      </select>
    </label>
  );
}

function SmartSwitch(props) {
  return (
    <button
      type="button"
      role="switch"
      class="zb-menu-item zb-smart"
      aria-checked={props.on ? 'true' : 'false'}
      disabled={props.busy}
      title="When a card sits in several boxes: on, Pokoin picks the box (the sold copy first, then the oldest); off, you choose."
      onClick={() => props.onChange(!props.on)}
    >
      <PinIcon />
      <span>Smart locations</span>
      <span class="zb-switch" aria-hidden="true" />
    </button>
  );
}

/** The menu behind the three dots: a popover on a computer, a sheet on a phone. */
function PackMenu(props) {
  const [open, setOpen] = createSignal(false);
  let box;
  createEffect(open, (on) => {
    if (!on) return undefined;
    const outside = (event) => { if (!box?.contains(event.target)) setOpen(false); };
    const escape = (event) => { if (event.key === 'Escape') setOpen(false); };
    document.addEventListener('pointerdown', outside);
    document.addEventListener('keydown', escape);
    return () => {
      document.removeEventListener('pointerdown', outside);
      document.removeEventListener('keydown', escape);
    };
  });
  return (
    <div class="zb-menu" ref={box}>
      <button type="button" class="zb-pill is-round" aria-label="More: switch list, print, export, sort" aria-expanded={open() ? 'true' : 'false'} onClick={() => setOpen((on) => !on)}>
        <MoreIcon size={19} />
      </button>
      <Show when={open()}>
        <div class="zb-menu-shade" onClick={() => setOpen(false)} />
        <div class="zb-menu-box">
          <div class="zb-menu-tools">{props.children}</div>
          <Show when={props.smart}>{(desk) => <SmartSwitch on={desk().smart} busy={desk().sortBusy} onChange={desk().setSmart} />}</Show>
          <For each={props.items.filter((item) => !item.hidden)}>
            {(item) => (
              <button type="button" class={['zb-menu-item', { 'is-on': item.on }]} disabled={item.disabled} onClick={() => { setOpen(false); item.run(); }}>
                {item.icon()}
                {item.label}
              </button>
            )}
          </For>
        </div>
      </Show>
    </div>
  );
}

/**
 * Head of the picking page: progress, search, sort, view and the menu.
 * `desk` carries what the page owns (reload, sort, view, menu items); without
 * `progress` (an empty or waiting list) only the title and the menu are shown.
 */
export default function PackHead(props) {
  const desk = () => props.desk;
  const zoomable = () => desk().view === 'images-vertical' || desk().view === 'images-horizontal';
  const width = () => `${props.progress.total ? Math.round((props.progress.picked / props.progress.total) * 1000) / 10 : 0}%`;
  const tools = () => (
    <>
      <SortSelect value={desk().sort} options={props.sortOptions || []} onChange={desk().setSort} />
      <Show when={zoomable()}><GridZoomControl value={desk().zoom} onChange={desk().setZoom} /></Show>
    </>
  );
  const viewButton = (id, label, icon) => (
    <button type="button" class={{ on: desk().view === id }} aria-pressed={desk().view === id ? 'true' : 'false'} aria-label={label} onClick={() => desk().setView(id)}>
      {icon()}
      <span>{label}</span>
    </button>
  );
  const viewToggle = () => (
    <div class="zb-view" role="group" aria-label="View">
      {viewButton('list', 'List', () => <ListIcon size={18} />)}
      {viewButton('images-vertical', 'Grid', () => <GridIcon size={18} />)}
    </div>
  );
  return (
    <header class="zb-head">
      <div class="zb-head-row">
        {desk().nav}
        <div class="zb-head-title">
          <h1>{props.title}</h1>
          <p class="zb-said" aria-live="polite">{props.said}</p>
        </div>
        <Show when={props.progress}>
          <div class="zb-progress">
            <span><strong>{props.progress.picked}<i> / {props.progress.total}</i></strong><small>{props.progress.value}</small></span>
            <div class="zb-bar" role="progressbar" aria-label="Picked" aria-valuemin="0" aria-valuemax={props.progress.total} aria-valuenow={props.progress.picked}>
              <span style={{ width: width() }} />
            </div>
          </div>
        </Show>
        <div class="zb-head-actions">
          <Show when={props.canUndo}>
            <button type="button" class="zb-pill zb-undo-top" disabled={props.undoOff} onClick={props.onUndo}><UndoIcon size={18} />Undo</button>
          </Show>
          <Show when={props.progress}><div class="zb-only-phone">{viewToggle()}</div></Show>
          <Show when={props.warning}>
            {(note) => <button type="button" class="zb-pill is-warn" title={note().title} onClick={note().run}><WarnIcon size={18} />{note().text}</button>}
          </Show>
          <button type="button" class={['zb-pill', 'is-round', 'zb-refresh', { 'is-busy': desk().loading }]} aria-label={desk().loading ? 'Refreshing' : 'Refresh'} title={desk().refreshedAt ? `Refreshed at ${desk().refreshedAt}` : 'Refresh'} disabled={desk().loading || desk().offline} onClick={desk().refresh}>
            <RefreshIcon size={19} />
          </button>
          <PackMenu items={[...(props.menu || []), ...desk().menu]} smart={props.progress ? desk() : null}>
            <Show when={props.progress}>{tools()}</Show>
          </PackMenu>
        </div>
      </div>
      <Show when={props.progress}>
        <div class="zb-head-row is-tools">
          <input
            type="search"
            class="zb-find"
            aria-label="Find a card in this pack"
            placeholder="Find name, set, number or box"
            value={props.query}
            onInput={(event) => props.onQuery(event.target.value)}
          />
          <div class="zb-only-wide">{tools()}</div>
          <div class="zb-only-wide">{viewToggle()}</div>
        </div>
      </Show>
    </header>
  );
}
