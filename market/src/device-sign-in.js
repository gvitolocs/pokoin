/**
 * The computer's side of "sign in with your phone" (docs/SIGN_IN_WITH_PHONE.md): ask for a code, show it, poll until the
 * phone has answered, fetch a new one when it runs out. No DOM here; the caller passes the request function and the clock.
 * The secret that collects the sign-in stays in this closure: it is never part of a state the page can read.
 */
export const IDLE_MS = 5 * 60 * 1000;
export const RETRY_FIRST_MS = 20 * 1000;
export const RETRY_MAX_MS = 5 * 60 * 1000;
const POLL_SLOWEST_MS = 15 * 1000;

const CODE = /^[A-Za-z0-9_-]{22,43}$/;

/** The address in the QR. The code rides in the fragment, which browsers never send to a server. */
export function deviceSignInUrl(code, origin = 'https://pokoin.com') {
  return `${origin}/app/signin#${code}`;
}

/** The code of an address fragment, or ''. */
export function codeFromHash(hash) {
  const code = String(hash || '').replace(/^#/, '');
  return CODE.test(code) ? code : '';
}

/**
 * `phase`: off, loading, ready, seen, approved, idle (nobody is there; `press` starts again) or failed (retries by itself).
 * `turned` counts refusals and expiries, so the page can shake once for each.
 */
export function createDeviceSignIn({
  post, onChange, onToken, now = Date.now, setTimer = setTimeout, clearTimer = clearTimeout,
}) {
  let state = { phase: 'off', code: '', number: 0, endsAt: 0, lifeMs: 0, turned: 0 };
  let secret = '';
  let pollMs = 2000;
  let run = 0;
  let timer = null;
  let polling = false;
  let visible = true;
  let touchedAt = now();
  let retryMs = RETRY_FIRST_MS;
  let slowMs = 0;

  const set = (patch) => {
    state = { ...state, ...patch };
    onChange?.(state);
  };
  const later = (fn, ms) => {
    clearTimer(timer);
    timer = setTimer(fn, Math.max(0, ms));
  };
  const on = () => state.phase !== 'off' && state.phase !== 'approved';

  async function begin() {
    const mine = ++run;
    clearTimer(timer);
    polling = false;
    secret = '';
    slowMs = 0;
    if (now() - touchedAt > IDLE_MS) {
      set({ phase: 'idle', code: '' });
      return;
    }
    set({ phase: 'loading' });
    try {
      const fresh = await post('start', {});
      if (mine !== run) return;
      if (!CODE.test(fresh?.code) || !CODE.test(fresh?.secret)) throw new Error('no code');
      secret = fresh.secret;
      pollMs = Number(fresh.pollMs) || 2000;
      retryMs = RETRY_FIRST_MS;
      const lifeMs = Number(fresh.expiresInMs) || 90000;
      set({ phase: 'ready', code: fresh.code, number: Number(fresh.number) || 0, endsAt: now() + lifeMs, lifeMs });
      if (visible) later(step, pollMs);
    } catch {
      if (mine !== run) return;
      set({ phase: 'failed', code: '' });
      if (visible) later(begin, retryMs);
      retryMs = Math.min(retryMs * 2, RETRY_MAX_MS);
    }
  }

  function step() {
    if (!visible || polling) return;
    if (now() >= state.endsAt) begin();
    else poll();
  }

  async function poll() {
    const mine = run;
    polling = true;
    let answer = null;
    try {
      answer = await post('poll', { code: state.code, secret });
      slowMs = 0;
    } catch {
      slowMs = Math.min(Math.max(slowMs * 2, pollMs * 2), POLL_SLOWEST_MS);
    }
    if (mine !== run) return;
    polling = false;
    if (answer?.state === 'approved' && answer.customToken) {
      const token = answer.customToken;
      const mineNow = ++run;
      clearTimer(timer);
      secret = '';
      set({ phase: 'approved', code: '' });
      try {
        await onToken(token);
      } catch {
        if (mineNow === run) {
          set({ turned: state.turned + 1 });
          begin();
        }
      }
      return;
    }
    if (answer?.state === 'refused' || answer?.state === 'expired') {
      set({ turned: state.turned + 1 });
      begin();
      return;
    }
    // A phone that looks late is given more time; the computer waits with it.
    const endsAt = Math.max(state.endsAt, now() + (Number(answer?.expiresInMs) || 0));
    if (answer?.state === 'seen' && state.phase !== 'seen') {
      touchedAt = now();
      set({ phase: 'seen', endsAt });
    } else {
      state = { ...state, endsAt };
    }
    if (visible) later(step, Math.min(slowMs || pollMs, Math.max(0, state.endsAt - now())));
  }

  return {
    state: () => state,
    start() {
      if (on()) return;
      touchedAt = now();
      begin();
    },
    stop() {
      run += 1;
      clearTimer(timer);
      secret = '';
      polling = false;
      if (state.phase !== 'off') set({ phase: 'off', code: '' });
    },
    /** Somebody is at the computer. */
    touch() {
      touchedAt = now();
    },
    /** A press on a dimmed or failed code. */
    press() {
      touchedAt = now();
      if (state.phase === 'idle' || state.phase === 'failed') begin();
    },
    setVisible(value) {
      if (visible === Boolean(value)) return;
      visible = Boolean(value);
      if (!visible) {
        clearTimer(timer);
      } else if (state.phase === 'failed') begin();
      else if (state.phase === 'ready' || state.phase === 'seen') step();
    },
  };
}
