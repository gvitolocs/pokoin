import { createMemo, createSignal, For, Show } from 'solid-js';
import { gameIconSrc } from '@market/game.js';
import { gridZoomStyle } from '@market/grid-zoom.js';
import { boxTitle, groupUnits, isGroupDone, openUnits, pickableLines } from '@market/zero-boxes.js';
import { lineKeyOf } from '@market/zero-pick.js';
import BoxCard from './BoxCard.jsx';
import BoxNav from './BoxNav.jsx';
import { CheckAllIcon, CheckIcon, ChevronIcon } from './zero-icons.jsx';

const cards = (count) => `${count} card${count === 1 ? '' : 's'}`;

/** The game's own icon in the game's colour (`data-game` sets it). */
export function GameMark(props) {
  const src = () => gameIconSrc(props.game);
  return (
    <Show when={src()}>
      <span class="zb-game-icon" aria-hidden="true" style={{ '-webkit-mask-image': `url(${src()})`, 'mask-image': `url(${src()})` }} />
    </Show>
  );
}

/**
 * The pack box by box: a panel per box with "Pick all", its cards as rows or
 * tiles, and the boxes beside them. A box with nothing left folds to one line.
 */
export default function BoxView(props) {
  let root;
  const [unfolded, setUnfolded] = createSignal({});
  const gameUnits = createMemo(() => {
    const sums = {};
    for (const group of props.groups) sums[group.game] = (sums[group.game] || 0) + groupUnits(group);
    return sums;
  });
  const boxes = createMemo(() => props.groups.map((group) => ({
    key: group.key,
    game: group.game,
    gameLabel: group.gameLabel,
    short: boxTitle(group).short,
    open: openUnits(group, props.isDone),
    done: isGroupDone(group, props.isDone),
  })));
  const go = (key) => [...(root?.querySelectorAll('[data-box]') || [])]
    .find((node) => node.dataset.box === key)
    ?.scrollIntoView({ block: 'start', behavior: window.matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth' });

  function PickAll(own) {
    const lines = () => pickableLines(own.group.lines.map((entry) => entry.line), { isDone: props.isDone, isBusy: props.isBusy });
    const units = () => openUnits({ lines: lines() }, props.isDone);
    const running = () => props.batch?.key === own.group.key;
    return (
      <Show when={running() || units() > 0}>
        <button type="button" class="btn zb-pick-all" disabled={Boolean(props.batch)} onClick={() => props.onPickMany(lines(), own.group.key)}>
          <CheckAllIcon />
          {running()
            ? `${Math.min(props.batch.done + 1, props.batch.total)} / ${props.batch.total}`
            : `Pick ${units()}`}
        </button>
      </Show>
    );
  }

  return (
    <div class="zb-layout" ref={root}>
      <Show when={props.groups.length > 1}><BoxNav boxes={boxes()} mark={GameMark} onGo={go} /></Show>
      <div class="zb-main">
        <For each={props.groups} keyed={(group) => group.key}>
          {(group, index) => {
            const title = () => boxTitle(group());
            const full = () => isGroupDone(group(), props.isDone);
            const shown = () => !full() || Boolean(unfolded()[group().key]);
            const firstOfGame = () => !group().flat && group().game !== props.groups[index() - 1]?.game;
            return (
              <section class="zb-section" data-box={group().key} data-game={group().game} aria-label={title().name}>
                <Show when={firstOfGame()}>
                  <h2 class="zb-game"><GameMark game={group().game} />{group().gameLabel}<small>{gameUnits()[group().game]}</small></h2>
                </Show>
                <Show when={full()}>
                  <button
                    type="button"
                    class="zb-fold"
                    aria-expanded={shown() ? 'true' : 'false'}
                    onClick={() => setUnfolded((all) => ({ ...all, [group().key]: !all[group().key] }))}
                  >
                    <CheckIcon />
                    <span>{title().short}</span>
                    <small aria-label={`${cards(groupUnits(group()))} picked`}>{groupUnits(group())}</small>
                    <ChevronIcon size={18} />
                  </button>
                </Show>
                <Show when={shown()}>
                  <div class="zb-panel">
                    <Show when={!full()}>
                      <header class="zb-panel-head">
                        <span class="zb-panel-title">
                          <Show when={title().over}><small>{title().over}</small></Show>
                          <strong class={{ 'is-none': !group().box && !group().flat }}>{title().name}</strong>
                        </span>
                        <PickAll group={group()} />
                      </header>
                    </Show>
                    <div class={props.layout === 'grid' ? 'zb-grid' : 'zb-rows'} style={props.layout === 'grid' ? gridZoomStyle(props.zoom) : undefined}>
                      <For each={group().lines} keyed={(entry) => lineKeyOf(entry.line)}>
                        {(entry) => (
                          <BoxCard
                            layout={props.layout}
                            item={entry().line}
                            position={entry().position}
                            pick={props.pickOf(entry().line)}
                            done={props.isDone(entry().line)}
                            busy={props.isBusy(entry().line)}
                            note={props.notes?.[lineKeyOf(entry().line)]}
                            error={props.errors?.[lineKeyOf(entry().line)]}
                            pickedFrom={props.pickedFromOf?.(entry().line)}
                            onPick={props.onPick}
                            onUndo={props.onUndo}
                            onSwap={props.onSwap}
                            onIssue={props.onIssue}
                            onUnavailable={props.onUnavailable}
                            onClearIssue={props.onClearIssue}
                          />
                        )}
                      </For>
                    </div>
                  </div>
                </Show>
              </section>
            );
          }}
        </For>
        <Show when={!props.groups.length}><p class="zb-empty">{props.empty}</p></Show>
      </div>
    </div>
  );
}
