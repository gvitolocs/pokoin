# Solid 2 on this site

The site runs `solid-js` 2.0.3. This page is our own guide: what we rely on, what has hurt us, and how to measure. Every
number here comes from that version or from this site. The full reference ships with the package and always matches it:
`solid/node_modules/solid-js/CHEATSHEET.md`, and `solid-js/skills/solid-2.0/SKILL.md` for 1.x habits to unlearn. Most guides on
the web, and the `solidjs-patterns` skill, describe Solid 1.

## Three rules that break pages

1. **The second function of an effect returns nothing, or a cleanup function.** Anything else is called as a cleanup later,
   throws, and *every* update on the page stops (`REACTIVITY_HALTED`). `createEffect(() => a(), () => count++)` is enough.
   Use braces. `src/lib/solid-effect-returns.test.js` checks it.
2. **A prop that holds JSX is built again each time it is read.** `Boolean(props.side)` and then `{props.side}` makes two of
   them: two sets of elements, two timers, two requests. Read it once: `const side = createMemo(() => props.side)`.
3. **An element exists once.** JSX in a constant at the top of a file is one element, and it moves to the last place that
   uses it. Keep functions there: `const ICONS = { tick: () => <path … /> }`.

## Work things out once

- A plain function in a component runs again for every binding that reads it. Ten bindings on `price()` are ten runs, and
  twenty after one change; a memo runs once, then twice. Make it a memo when more than one binding reads it and it does
  more than read a field.
- `createMemo(fn, { lazy: true })` does not run before somebody reads it. Use it for values that only some layouts need
  (`CardTile.jsx`).
- An effect runs its second function whenever a value it read has changed, even when the first function returns the same.
  `createEffect(() => total() > 10, …)` ran three times for three changes below ten; reading a memo, once.
- One selected row out of many: `createProjection`, not `selected() === id` in each row. In 100 rows a change runs 2 instead
  of 100.
- Several writes in one turn land together. Nothing to batch. A read right after a write still gives the old value until the
  turn ends, or until `flush()`.

## Lists and data

- New data for a list goes in with `reconcile(rows, 'id')` inside the store's setter. Rows that did not change keep their
  object and run nothing.
- `<For>` gives the item and an index function. With `keyed={false}` it gives an item function and a plain index.
- Do not build what cannot be seen. A rail builds the tiles that fit the window and the rest when a pointer, a finger or the
  keyboard reaches it (`Carousel.jsx`); the grid at the bottom of the homepage reads its data when somebody scrolls towards it
  (`whenNear` in `Home.jsx`).

## Code that loads

- `lazy(() => import(…))` for every page and for anything that opens on a click.
- Look at what an idle `import()` pulls in. A chunk group in `vite.config.js` takes along everything its modules import, so one
  shared 22 kB table once brought the 600 kB search ranker to every visitor. Shared pieces get a group of their own with a
  higher `priority`.
- Public files are served from `/market/` on the live site: `publicAssetSrc('games/magic.svg')`, never `'/games/magic.svg'`.

## Movement and drawing

Slow pages here were never Solid's fault. What costs, most expensive first:

- `filter: blur()` and `backdrop-filter` over or under something that moves. Draw a gradient instead.
- Anything that animates a colour, a shadow, a mask, a gradient angle or a size. Animate `transform` and `opacity` only.
- Movement that never ends, above all in several places at once: the browser redraws the box around all of them. Let small
  movements play a few times and stop. Placeholders off screen stand still.
- Hundreds of animated SVG shapes. Group them into a few paths.
- Pictures much larger than their box. A 660 × 920 scan takes 2.4 MB of memory whatever its file size.
- A shine or overlay on a button needs `pointer-events: none`, and a button never moves away under the pointer. A press that
  begins on one element and ends on another is no click, and a person holds the mouse for about 100 ms: test with
  `mouse.down()`, a pause and `mouse.up()`, because `click()` is too quick to show it.
- Reading `offsetLeft`, `offsetHeight` or `getBoundingClientRect` in the first paint.

`auth-calm.js` shows how to stand still on a computer that cannot keep up, and to rest when nobody is there.

## Measure

- Build it (`vite build`) and serve it with `node solid/scripts/preview.mjs --port 28510 --dist <dir>`. The dev server says
  nothing about memory or size.
- Measure the old and the new build side by side, several fresh browsers each, and compare the middle values. One reading of a
  page's memory can be off by 100 MB.
- Look at the live heap after a collection, main-thread time, the number of elements and the bytes received. Change one thing,
  measure, keep it or take it back.
- In dev, Solid prints a code for each mistake; `solid-js/skills/reactivity-diagnostics/SKILL.md` explains every one. Fix the cause,
  never hide it with `untrack`.

### What this brought the homepage (2027-01-01, 1440 × 900, middle of three runs)

| | before | after |
| --- | --- | --- |
| Live JavaScript memory | 22.0 MB | 8.4 MB |
| Page memory | 214 MB | 172 MB |
| Main-thread work | 499 ms | 350 ms |
| of that, script | 233 ms | 146 ms |
| Elements | 1,633 | 1,050 |
| Received | 4.2 MB | 2.7 MB |
