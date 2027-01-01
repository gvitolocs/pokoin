import { createEffect, createMemo, createSignal, For, Show } from 'solid-js';
import { formatDeckText, parseDeckText, textStyles } from '@market/decks/deck-text.js';
import { GAMES, gameSwitcherGames } from '@market/game.js';
import { useDialogFocusTrap } from '../../lib/a11y.js';
import CopyFeedback from '../CopyFeedback.jsx';
import { CloseIcon } from './DeckIcons.jsx';

/** Modal for importing a pasted decklist (with unknown-line guesses) or exporting in game styles. */
export default function DeckTextModal(props) {
  let dialogRef;
  const [mode, setMode] = createSignal(props.initialMode || 'import');
  const [importGame, setImportGame] = createSignal(props.gameId || 'pokemon');
  const [rawText, setRawText] = createSignal('');
  const [parsed, setParsed] = createSignal(null);
  const [pickedGuesses, setPickedGuesses] = createSignal({});
  const [exportStyle, setExportStyle] = createSignal('');
  const [copied, setCopied] = createSignal(false);

  useDialogFocusTrap(() => Boolean(props.open), () => dialogRef, () => props.onClose?.());

  createEffect(() => `${props.open}|${props.initialMode}|${props.gameId}`, () => {
    if (!props.open) return;
    const initMode = props.initialMode;
    const gid = props.gameId;
    setMode(initMode || 'import');
    setImportGame(gid || 'pokemon');
    setRawText('');
    setParsed(null);
    setPickedGuesses({});
    setCopied(false);
    const styles = textStyles(gid || 'pokemon');
    setExportStyle(styles[0]?.id || 'standard');
  });

  const activeGame = () => (props.allowGameSwitch ? importGame() : (props.gameId || 'pokemon'));
  const styles = createMemo(() => textStyles(activeGame()));
  const exportText = createMemo(() => {
    if (!props.deck || mode() !== 'export') return '';
    return formatDeckText(activeGame(), props.deck, exportStyle() || styles()[0]?.id, props.index);
  });

  async function runParse() {
    const idx = props.indexForGame ? await props.indexForGame(activeGame()) : props.index;
    const res = parseDeckText(activeGame(), rawText(), idx);
    setParsed(res);
    setPickedGuesses({});
  }

  function toggleGuess(lineNo, guess) {
    setPickedGuesses((prev) => ({
      ...prev,
      [lineNo]: prev[lineNo]?.key === guess.key ? null : guess,
    }));
  }

  function applyImport() {
    const result = parsed();
    if (!result) return;
    const extra = Object.values(pickedGuesses())
      .filter(Boolean)
      .map((g) => ({ key: g.key, cardId: String(g.cardId || ''), name: g.name, number: g.number || '', set: g.set || '', section: 'main', qty: 1 }));
    const items = [...result.items, ...extra];
    if (!items.length) return;
    props.onImport?.({ game: activeGame(), items, name: result.name });
    props.onClose?.();
  }

  async function copyExport() {
    if (!exportText()) return;
    try {
      await navigator.clipboard.writeText(exportText());
      setCopied(true);
      setTimeout(() => setCopied(false), 1800);
    } catch {
      // Clipboard blocked in some browser contexts.
    }
  }

  const gameOptions = () => {
    const list = gameSwitcherGames();
    return list.length ? list : Object.values(GAMES).slice(0, 12);
  };

  return (
    <Show when={props.open}>
      <div class="dk-modal-scrim" onClick={(e) => { if (e.target === e.currentTarget) props.onClose?.(); }}>
        <div
          class="dk-modal"
          role="dialog"
          aria-modal="true"
          aria-labelledby="dk-text-modal-title"
          ref={(node) => { dialogRef = node; }}
        >
          <header class="dk-modal-head">
            <h3 id="dk-text-modal-title">{mode() === 'export' ? 'Export deck' : 'Import deck'}</h3>
            <Show when={props.deck}>
              <div class="dk-seg" role="tablist">
                <button type="button" role="tab" aria-selected={String(mode() === 'import')} class={{ on: mode() === 'import' }} onClick={() => setMode('import')}>Import</button>
                <button type="button" role="tab" aria-selected={String(mode() === 'export')} class={{ on: mode() === 'export' }} onClick={() => setMode('export')}>Export</button>
              </div>
            </Show>
            <button type="button" class="dk-icon-btn" aria-label="Close" onClick={() => props.onClose?.()}>
              <CloseIcon size={18} />
            </button>
          </header>

          <Show
            when={mode() === 'import'}
            fallback={(
              <div class="dk-modal-body">
                <div class="dk-style-row" role="group" aria-label="Export style">
                  <For each={styles()}>
                    {(st) => (
                      <button
                        type="button"
                        class={['dk-mini-chip', { on: (exportStyle() || styles()[0]?.id) === st.id }]}
                        onClick={() => setExportStyle(st.id)}
                      >
                        {st.label}
                      </button>
                    )}
                  </For>
                </div>
                <textarea class="dk-textarea" readonly value={exportText()} rows={12} aria-label="Exported decklist" />
                <div class="dk-modal-foot">
                  <button type="button" class="btn ghost" onClick={() => props.onClose?.()}>Close</button>
                  <button type="button" class="btn ui-copy-btn" data-done={copied() ? '' : undefined} onClick={copyExport}>
                    <CopyFeedback copied={copied()} label="Copy list" doneLabel="Copied" />
                  </button>
                </div>
              </div>
            )}
          >
            <div class="dk-modal-body">
              <Show when={props.allowGameSwitch}>
                <label class="dk-field-row">
                  <span>Game</span>
                  <select value={importGame()} onChange={(e) => { setImportGame(e.currentTarget.value); setParsed(null); }}>
                    <For each={gameOptions()}>
                      {(g) => <option value={g.id}>{g.name}</option>}
                    </For>
                  </select>
                </label>
              </Show>

              <textarea
                class="dk-textarea"
                rows={8}
                placeholder="4x OP01-016 or Pokémon: 13..."
                aria-label="Paste decklist text"
                value={rawText()}
                onInput={(e) => setRawText(e.currentTarget.value)}
              />

              <div class="dk-modal-foot">
                <button type="button" class="btn ghost" onClick={runParse} disabled={!rawText().trim()}>
                  Check list
                </button>
                <Show when={parsed()}>
                  {(res) => (
                    <button
                      type="button"
                      class="btn"
                      disabled={!res().items.length && !Object.values(pickedGuesses()).some(Boolean)}
                      onClick={applyImport}
                    >
                      Import {res().items.reduce((s, i) => s + i.qty, 0) + Object.values(pickedGuesses()).filter(Boolean).length}
                    </button>
                  )}
                </Show>
              </div>

              <Show when={parsed()}>
                {(res) => (
                  <div class="dk-parse-summary">
                    <div class="dk-parse-line">
                      <strong>{res().items.reduce((s, i) => s + i.qty, 0)} cards matched</strong>
                      <Show when={res().unknown.length > 0}>
                        <span class="dk-warn-pill">{res().unknown.length} unknown</span>
                      </Show>
                    </div>
                    <Show when={res().unknown.length > 0}>
                      <ul class="dk-unknown-list">
                        <For each={res().unknown}>
                          {(u) => (
                            <li class="dk-unknown-row">
                              <span class="dk-unknown-text">L{u.line}: {u.text}</span>
                              <Show when={u.guesses?.length}>
                                <div class="dk-guess-row">
                                  <For each={u.guesses}>
                                    {(g) => (
                                      <button
                                        type="button"
                                        class={['dk-mini-chip', { on: pickedGuesses()[u.line]?.key === g.key }]}
                                        onClick={() => toggleGuess(u.line, g)}
                                      >
                                        {g.name}
                                      </button>
                                    )}
                                  </For>
                                </div>
                              </Show>
                            </li>
                          )}
                        </For>
                      </ul>
                    </Show>
                  </div>
                )}
              </Show>
            </div>
          </Show>
        </div>
      </div>
    </Show>
  );
}
