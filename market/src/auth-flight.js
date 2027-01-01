/**
 * The end of a sign-in: the sign-in page's cards gather into a ring under Poko, spin faster, and burst open onto the next
 * page. The layer hangs on `document.body`, so it outlives the page change underneath it. Whatever goes wrong here, `go`
 * is called: the movement never stands between a visitor and the page.
 */
export const GATHER_MS = 620;
export const GO_MS = 1000;
export const SPIN_MS = 2050;
export const BURST_MS = 700;
export const WAIT_MAX_MS = 5000;

/** As drawn in auth-stage.css: the sheet's hole and half its width, and the ring's radius. */
const HOLE_PX = 40;
const SHEET_PX = 800;
const RING_PX = 180;

const TURN = Math.PI * 2;
const clamp = (v) => Math.min(1, Math.max(0, v));
const ease = (v) => (v < 0.5 ? 4 * v * v * v : 1 - ((-2 * v + 2) ** 3) / 2);
const overshoot = (v) => 1 + 2.7 * (v - 1) ** 3 + 1.7 * (v - 1) ** 2;

/** How far the ring has turned at `t` ms, in radians. After the spin it keeps its last speed while the page loads. */
export function ringAngle(t) {
  const u = Math.max(0, t) / SPIN_MS;
  const spun = Math.min(u, 1);
  return TURN * (0.18 * spun + 1.5 * spun ** 2.5 + 3.93 * (u - spun));
}

/** Radius of the round opening for a burst that is `o` (0..1) done. */
export const openingRadius = (o, far) => far * o * o * (3 - 2 * o);

/** Places on the ring by the clock position the cards start from, so their paths do not cross. */
export function ringPlaces(starts) {
  const places = new Array(starts.length);
  starts.map((s, i) => ({ i, a: Math.atan2(s.y, s.x) })).sort((a, b) => a.a - b.a)
    .forEach(({ i }, k) => { places[i] = (k / starts.length) * TURN; });
  return places;
}

/**
 * Where one card is: offsets from the middle of the window, turn and tilt. `o` is how far the burst has come. Cards at the
 * back of the ring fade during it, the ones in front fly past the viewer.
 */
export function cardPose({ start, place, t, o = 0, width, height }) {
  const k = ease(clamp(t / GATHER_MS));
  const open = o * o;
  const angle = place + ringAngle(t);
  const ring = Math.min(width * 0.37, 500);
  const r = ring * (1 - 0.16 * ease(clamp((t - 900) / (SPIN_MS - 900)))) * (1 + open * 3.4);
  const x = r * Math.sin(angle);
  const y = Math.sin(angle * 2) * 26 + Math.cos(angle) * ring * 0.13 + open * Math.sin(place * 3) * height * 0.5;
  const z = r * Math.cos(angle) * (width < 760 ? 0.75 : 1) * (1 - o * 0.4) - 120;
  return {
    x: start.x + (x - start.x) * k,
    y: start.y + (y - start.y) * k,
    z: z * k,
    turn: angle * k,
    tilt: Math.sin(angle) * 7 * k,
    fade: Math.cos(angle) > 0 ? 1 : 1 - clamp((o - 0.35) / 0.45),
  };
}

function node(parent, name, style) {
  const el = document.createElement(name === 'img' ? 'img' : 'div');
  el.className = `as-f-${name}`;
  if (name === 'img') {
    el.alt = '';
    el.decoding = 'async';
  }
  Object.entries(style || {}).forEach(([key, value]) => el.style.setProperty(key, value));
  parent.append(el);
  return el;
}

function build(cards, poko, light) {
  const layer = node(document.body, 'layer');
  layer.setAttribute('aria-hidden', 'true');
  const hole = node(layer, 'hole');
  const sky = node(layer, 'sky');
  const ring = node(layer, 'ring');
  const core = node(layer, 'core');
  const glow = light ? null : node(core, 'glow');
  const swirl = light ? null : node(core, 'swirl');
  const mascot = node(core, 'img');
  mascot.src = poko;
  const room = node(layer, 'room');
  const flying = cards.map(({ el, back }) => {
    const face = el.querySelector('img');
    const box = face.getBoundingClientRect();
    const card = node(room, 'card', { width: `${el.offsetWidth}px`, '--g': el.style.getPropertyValue('--g') });
    const front = node(card, 'img');
    front.classList.add('as-f-front');
    front.src = face.currentSrc || face.src;
    front.style.transform = getComputedStyle(face).transform;
    const reverse = node(card, 'img');
    reverse.classList.add('as-f-back');
    reverse.src = back;
    return {
      card,
      front,
      start: { x: box.left + box.width / 2 - innerWidth / 2, y: box.top + box.height / 2 - innerHeight / 2 },
    };
  });
  const places = ringPlaces(flying.map((f) => f.start));
  flying.forEach((f, i) => { f.place = places[i]; });
  return { layer, hole, sky, ring, glow, swirl, mascot, flying };
}

/**
 * `cards`: `[{ el, back }]`, the page's floating cards and the address of each back. `stage`: the page's root, which gets
 * the class `is-leaving`. `go()` changes the page. `settled()` resolves when the new page has something to show.
 * `opens: false` for a page that replaces this document: no opening, the ring turns until the browser leaves.
 */
export function flyInto({ cards, stage, poko, go, settled, opens = true }) {
  let gone = false;
  const leave = () => {
    if (gone) return;
    gone = true;
    go();
  };
  const still = typeof document === 'undefined' || document.hidden
    || matchMedia('(prefers-reduced-motion: reduce)').matches || !cards.length;
  if (still) {
    leave();
    return Promise.resolve();
  }
  return new Promise((resolve) => {
    let frame = 0;
    let parts = null;
    let burstAt = Infinity;
    let ready = false;
    const timers = [];
    const swallow = (event) => {
      if (event.key === 'Escape') {
        end();
        return;
      }
      event.preventDefault();
      event.stopPropagation();
    };
    function end() {
      cancelAnimationFrame(frame);
      timers.forEach(clearTimeout);
      removeEventListener('keydown', swallow, true);
      parts?.layer.remove();
      parts = null;
      try { leave(); } finally { resolve(); }
    }
    try {
      parts = build(cards, poko, stage?.classList.contains('is-calm'));
      const { layer, hole, sky, ring, glow, swirl, mascot, flying } = parts;
      addEventListener('keydown', swallow, true);
      stage?.classList.add('is-leaving');
      void layer.offsetWidth;
      flying.forEach(({ front }) => { front.style.transform = 'none'; });
      const t0 = performance.now();
      const far = Math.hypot(innerWidth, innerHeight) / 2 + 40;
      const lift = flying[0].card.offsetHeight * 0.62;
      const depart = () => {
        if (gone) return;
        try {
          leave();
          Promise.resolve(settled?.()).catch(() => {}).then(() => { ready = true; });
        } catch {
          end();
        }
      };
      // Frames stop in a hidden tab; these do not.
      timers.push(setTimeout(depart, (opens ? GO_MS : SPIN_MS) + 250));
      timers.push(setTimeout(end, WAIT_MAX_MS + BURST_MS + 600));
      const draw = (at) => {
        const t = at - t0;
        if (t >= (opens ? GO_MS : SPIN_MS)) depart();
        if (opens && burstAt === Infinity && t >= SPIN_MS && (ready || t >= WAIT_MAX_MS)) burstAt = t;
        const o = clamp((t - burstAt) / BURST_MS);
        flying.forEach(({ card, start, place }) => {
          const p = cardPose({ start, place, t, o, width: innerWidth, height: innerHeight });
          card.style.visibility = p.z > 1000 || p.fade <= 0 ? 'hidden' : '';
          card.style.opacity = p.fade;
          card.style.transform = `translate(-50%,-50%) translate3d(${p.x}px,${p.y}px,${p.z}px) rotateY(${p.turn}rad) rotateZ(${p.tilt}deg)`;
        });
        const opening = openingRadius(clamp((t - burstAt - 80) / BURST_MS), far);
        const open = opening > 0;
        // While closed the coloured sky covers the page. The sheet with the hole takes over as the sky fades.
        sky.style.opacity = open ? 1 - clamp((t - burstAt - 80) / 180) : clamp((t - 120) / 560);
        if (open) {
          hole.style.visibility = 'visible';
          ring.style.visibility = 'visible';
          // The sheet always reaches past the corners, so the smallest hole is about its own size.
          const radius = Math.max(opening, (HOLE_PX * far) / SHEET_PX);
          hole.style.transform = `scale(${radius / HOLE_PX})`;
          ring.style.transform = `scale(${radius / RING_PX})`;
        }
        if (glow) {
          const shine = clamp((t - 350) / 950) * (1 - clamp((o - 0.35) / 0.4));
          const size = 0.35 + 0.75 * ease(clamp((t - 300) / (SPIN_MS - 300))) + o * o * 0.9;
          glow.style.opacity = shine;
          swirl.style.opacity = shine;
          glow.style.transform = `translate(-50%,-50%) scale(${size})`;
          swirl.style.transform = `translate(-50%,-50%) rotate(${ringAngle(t) * 1.1}rad) scale(${size})`;
        }
        const grow = clamp((t - 260) / 500);
        mascot.style.transform = `translate(-50%,-50%) translateY(${-(lift + Math.abs(Math.sin(t / 190)) * 26) * (1 - o * o)}px) scale(${
          grow ? overshoot(grow) * (1 + o * o * 1.2) * (1 - clamp((o - 0.5) / 0.35)) : 0})`;
        if (t > burstAt + BURST_MS + 120) end();
        else frame = requestAnimationFrame(draw);
      };
      const safely = (at) => {
        try { draw(at); } catch { end(); }
      };
      frame = requestAnimationFrame(safely);
    } catch {
      end();
    }
  });
}
