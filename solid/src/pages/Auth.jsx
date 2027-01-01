import { createEffect, createMemo, createSignal, For, Match, onSettled, Show, Switch, untrack } from 'solid-js';
import { useLocation } from '@solidjs/router';
import { useGameNavigate } from '../lib/game-navigate.js';
import { getJson } from '@market/api.js';
import { authAsset } from '@market/auth-cards.js';
import { flyInto } from '@market/auth-flight.js';
import { googleAuthPopupFailed, isAuthFramed, topLevelLoginUrl } from '@market/auth-google.js';
import { safeAuthPath } from '@market/auth-path.js';
import {
  authErrorMessage,
  classifyVerifyError,
  EMAIL_UNAVAILABLE_CODE,
  EMAIL_UNAVAILABLE_MESSAGE,
  emailUnavailableError,
  isEmailUnavailable,
  isNativeVerifiedReturn,
  isPendingLoginError,
  RESEND_COOLDOWN_MS,
  resendCooldownRemainingMs,
  showsEmailUnavailable,
  signupTokenFromSearch,
  verificationEmailNotSent,
} from '@market/email-signup.js';
import {
  firebaseAuth,
  GoogleAuthProvider,
  getRedirectResult,
  signInWithCustomToken,
  signInWithEmailAndPassword,
  signInWithPopup,
  signInWithRedirect,
} from '@market/firebase-signin.js';
import { isStaticSitePath } from '@market/punchouts.js';
import { trackJourney } from '@market/ux-journey.js';
import AuthStage, { createMedia } from '../components/auth/AuthStage.jsx';
import AuthIcon, { GoogleMark } from '../components/auth/icons.jsx';
import { noindexPage } from '../components/auth/noindex.js';
import PhoneSignIn from '../components/auth/PhoneSignIn.jsx';
import { loadAuth } from '../stores/auth.js';

/** The journey names the error code the message was already chosen from; the
 * sentence itself is for the visitor and the journal, not for the event. */
function trackAuthError(where, err, fallback) {
  // A refused mail keeps its reason in the API body, not on the error.
  if (isEmailUnavailable(err)) err = { code: EMAIL_UNAVAILABLE_CODE };
  trackJourney('error_shown', { type: where, code: String(err?.code || fallback) });
}

async function requestVerificationEmail(payload) {
  const answer = await getJson('/api/register-email', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload),
  });
  // A 2xx that says no mail was sent is a failure, not "check your email".
  if (verificationEmailNotSent(answer)) throw emailUnavailableError();
  return answer;
}

function verifySignupTokenRequest(token) {
  return getJson('/api/verify-email-signup', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ token }),
  });
}

const TITLES = {
  signup: 'Create account · Pokoin',
  pending: 'Check your email · Pokoin',
  verifying: 'Verifying your email · Pokoin',
  login: 'Sign in · Pokoin',
};

const GAME_MARKS = ['pokemon', 'one-piece', 'magic', 'yugioh', 'lorcana', 'digimon', 'star-wars', 'riftbound', 'dragon-ball-super'];

/** How long the Google window may stay silent before the page offers to go on in this tab. */
const GOOGLE_PATIENCE_MS = 6000;
/** A sign-in this page started leaves by its own hand; after this it leaves anyway. */
const FINISH_LATEST_MS = 4000;

/** The fields an error is about, so that they can shake. */
function errorFields(code) {
  if (/invalid-(?:login-)?credentials?$/.test(code)) return ['email', 'password'];
  if (/email|user-not-found/.test(code)) return ['email'];
  return /password/.test(code) ? ['password'] : [];
}

/** Resolves when the page under the flight has something to show. */
function pageSettled() {
  return new Promise((resolve) => {
    const look = () => {
      const page = document.querySelector('.as-page') ? null : document.querySelector('.page');
      if (page && page.getAttribute('aria-busy') !== 'true') setTimeout(resolve, 200);
      else setTimeout(look, 60);
    };
    look();
  });
}

/**
 * /auth: email sign-in, email sign-up with a verification link, a phone that is already signed in (QR), Google (popup,
 * redirect, or a top-level tab when framed by the extension side panel) and wallet. This page loads firebase/auth itself.
 */
export default function Auth() {
  const navigate = useGameNavigate();
  const location = useLocation();
  // The query is read once, as React's first render did.
  const search = untrack(() => location.search);
  const params = new URLSearchParams(search);
  const safeFrom = safeAuthPath(params.get('from'));
  // Pokoin News pages are static files outside the SPA: full page load there.
  const leave = (to) => {
    if (isStaticSitePath(to)) window.location.replace(to);
    else navigate(to, { replace: true });
  };
  const signupToken = signupTokenFromSearch(search);
  const verifiedReturn = isNativeVerifiedReturn(search);
  // /join/<code> sends new collectors straight to Create account. Native
  // Firebase action-code returns (?verified=1) land here as a plain sign-in.
  const [mode, setMode] = createSignal(params.get('mode') === 'signup' && !verifiedReturn ? 'signup' : 'login');
  const [email, setEmail] = createSignal('');
  const [password, setPassword] = createSignal('');
  const [username, setUsername] = createSignal('');
  const [error, setError] = createSignal('');
  const [notice, setNotice] = createSignal(verifiedReturn ? 'Email verified. Sign in to continue.' : '');
  // '' | 'email' | 'google' | 'resend': only the control that works shows it.
  const [busy, setBusy] = createSignal('');
  const [googleSlow, setGoogleSlow] = createSignal(false);
  const [shaking, setShaking] = createSignal([]);
  const [showPassword, setShowPassword] = createSignal(false);
  const [shy, setShy] = createSignal(false);
  const [finished, setFinished] = createSignal(false);
  // PENDING_EMAIL_VERIFICATION screen state.
  const [pendingEmail, setPendingEmail] = createSignal('');
  const [resendReadyAt, setResendReadyAt] = createSignal(0);
  const [now, setNow] = createSignal(Date.now());
  // Inside a minute the server answers 429 and does not say whether the last
  // mail went out, so this tab keeps the last answer it saw.
  let mailUnavailable = false;

  async function askVerificationEmail(payload) {
    try {
      const answer = await requestVerificationEmail(payload);
      mailUnavailable = false;
      return answer;
    } catch (err) {
      if (isEmailUnavailable(err)) mailUnavailable = true;
      throw err;
    }
  }

  // A phone cannot scan itself; a narrow window with a mouse (the side panel) still gets the code.
  const handheld = createMedia('(max-width: 760px) and (pointer: coarse)');
  let stage = null;
  let signingHere = false;
  let googleTry = 0;
  let left = false;

  /** Leaves once, however many answers arrive. `flight` is for a sign-in that somebody just watched happen here. */
  function finish(to, { flight = false } = {}) {
    if (left) return;
    left = true;
    setFinished(true);
    if (!flight || !stage) {
      leave(to);
      return;
    }
    const { cards, root } = stage;
    stage = null;
    flyInto({
      cards: cards(),
      stage: root,
      poko: authAsset('brand/pokoin-mascot.svg'),
      go: () => leave(to),
      settled: pageSettled,
      opens: !isStaticSitePath(to),
    });
  }

  function fail(where, err, code, message) {
    trackAuthError(where, err, code);
    setError(message);
    setShaking(errorFields(String(err?.code || '')));
    setTimeout(() => setShaking([]), 600);
  }

  // Keep the shared auth store in step (header avatar, session hint).
  loadAuth().catch(() => {});

  createEffect(mode, (value) => {
    document.title = TITLES[value] || TITLES.login;
  });

  onSettled(() => {
    const indexAgain = noindexPage();
    let cancelled = false;
    let stop = () => {};
    // The pending/verification screens own this page; auto-redirecting an
    // already-signed-in user away from them would abandon a verification.
    if (!signupToken && !verifiedReturn) {
      getRedirectResult(firebaseAuth)
        .then((result) => {
          if (!cancelled && result?.user) {
            trackJourney('signin_completed', { type: 'google_redirect' });
            finish(safeFrom);
          }
        })
        .catch((err) => {
          if (!cancelled) {
            fail('google_redirect', err, 'auth_failed', authErrorMessage(err, 'Google sign-in failed.'));
          }
        });
      stop = firebaseAuth.onAuthStateChanged((user) => {
        if (cancelled || !user) return;
        // A sign-in made here ends with `finish` below; this only covers one that never answers.
        if (signingHere) setTimeout(() => finish(safeFrom), FINISH_LATEST_MS);
        else finish(safeFrom);
      });
    }
    // One token verifies once.
    if (signupToken) verifySignupToken(signupToken);
    return () => {
      cancelled = true;
      stop();
      indexAgain();
    };
  });

  createEffect(
    () => mode() === 'pending',
    (pending) => {
      if (!pending) return undefined;
      const timer = setInterval(() => setNow(Date.now()), 1000);
      return () => clearInterval(timer);
    },
  );

  function enterPendingState(verifiedEmail) {
    setPendingEmail(verifiedEmail);
    setResendReadyAt(Date.now());
    setNow(Date.now());
    setError('');
    setNotice('');
    setMode('pending');
  }

  async function verifySignupToken(token) {
    setMode('verifying');
    setError('');
    try {
      const result = await verifySignupTokenRequest(token);
      // The account is ACTIVE on the server at this point; mint the session
      // from the custom token so the user lands inside the app signed in.
      await signInWithCustomToken(firebaseAuth, result.customToken);
      // The verification link is the moment the account exists: this is the
      // signup finishing, and the session arrives with it. One row per tab —
      // remounting /auth with the same ?token= must not create the account twice.
      trackJourney('signup_completed', { type: 'email_verify' }, { reportKey: 'signup' });
      finish(safeAuthPath(result.redirectPath, safeFrom), { flight: true });
    } catch (err) {
      const classified = classifyVerifyError(err);
      trackAuthError('email_verify', err, 'verify_failed');
      setMode(classified.kind === 'expired' ? 'signup' : 'login');
      if (classified.kind === 'expired') {
        setNotice('This verification link expired. Create the account again to get a fresh link.');
      }
      setError(classified.message);
    }
  }

  async function onEmail(event) {
    event.preventDefault();
    const signup = mode() === 'signup';
    const address = email().trim();
    abandonGoogle();
    setBusy('email');
    setError('');
    setNotice('');
    signingHere = true;
    try {
      if (signup) {
        trackJourney('signup_started', { type: 'email' });
        // The Pokoin account stays pending until the emailed link is opened;
        // no Firebase identity exists until the backend verifies the token.
        await askVerificationEmail({
          email: address,
          password: password(),
          username: username().trim(),
          redirectPath: safeFrom,
        });
        enterPendingState(address);
        return;
      }
      try {
        await signInWithEmailAndPassword(firebaseAuth, address, password());
      } catch (err) {
        // A signup that was never verified has no Firebase identity, so the
        // sign-in fails like a missing account. Probe the pending state and
        // send them to the check-your-email screen instead.
        if (isPendingLoginError(err?.code) && address) {
          let probed = null;
          let probeError = null;
          try {
            probed = await askVerificationEmail({ resend: true, email: address });
          } catch (probe) {
            probeError = probe;
          }
          // The mail never went out — or this tab remembers that it did not:
          // say that, not "Email or password is not right."
          if (showsEmailUnavailable(probeError, mailUnavailable)) throw probeError;
          // A 429 still proves a pending verification exists for this email.
          if (probed || probeError?.status === 429) {
            enterPendingState(address);
            if (!probed) {
              setResendReadyAt(Date.now() - RESEND_COOLDOWN_MS + (probeError.body?.retryAfterSec || 60) * 1000);
              setNotice(probeError.message);
            }
            return;
          }
        }
        throw err;
      }
      trackJourney('signin_completed', { type: 'password' });
      finish(safeFrom, { flight: true });
    } catch (err) {
      fail(signup ? 'signup' : 'signin', err, 'auth_failed', showsEmailUnavailable(err, mailUnavailable)
        ? EMAIL_UNAVAILABLE_MESSAGE
        : authErrorMessage(err, signup ? 'Registration failed.' : 'Sign in failed.'));
    } finally {
      signingHere = false;
      setBusy('');
    }
  }

  async function onResend() {
    setBusy('resend');
    setError('');
    try {
      await askVerificationEmail({ resend: true, email: pendingEmail() });
      setResendReadyAt(Date.now());
    } catch (err) {
      const unavailable = showsEmailUnavailable(err, mailUnavailable);
      // A 429 inside the minute proves nothing about the last mail, so it
      // restarts nothing either.
      if (err?.status === 429 && !unavailable) {
        const retryAfterSec = Number(err.body?.retryAfterSec) || 60;
        setResendReadyAt(Date.now() - RESEND_COOLDOWN_MS + retryAfterSec * 1000);
      }
      setError(unavailable
        ? EMAIL_UNAVAILABLE_MESSAGE
        : authErrorMessage(err, 'Could not resend the verification email.'));
    } finally {
      setBusy('');
    }
  }

  function switchMode(next) {
    setMode(next);
    setError('');
    setNotice('');
  }

  /** A Google window that is still open no longer decides anything on this page. */
  function abandonGoogle() {
    googleTry += 1;
    signingHere = false;
    setGoogleSlow(false);
  }

  async function onGoogle() {
    abandonGoogle();
    const mine = googleTry;
    setBusy('google');
    setError('');
    const patience = setTimeout(() => { if (mine === googleTry) setGoogleSlow(true); }, GOOGLE_PATIENCE_MS);
    try {
      // Extension side panel is COEP/COOP isolated. A Firebase popup from that
      // iframe is blank or auth/popup-blocked. Finish Google on a real tab.
      if (isAuthFramed()) {
        const opened = window.open(topLevelLoginUrl(window.location.origin, safeFrom), 'pokoin-google-auth');
        if (!opened) {
          throw new Error('Allow popups for pokoin.com, then try Google sign-in again.');
        }
        return;
      }
      signingHere = true;
      await signInWithPopup(firebaseAuth, new GoogleAuthProvider());
      trackJourney('signin_completed', { type: 'google' });
      finish(safeFrom, { flight: true });
    } catch (err) {
      if (mine !== googleTry) return;
      if (googleAuthPopupFailed(err)) {
        await signInWithRedirect(firebaseAuth, new GoogleAuthProvider());
        return;
      }
      fail('google', err, 'auth_failed', authErrorMessage(err, 'Google sign-in failed.'));
    } finally {
      clearTimeout(patience);
      if (mine === googleTry) {
        signingHere = false;
        setGoogleSlow(false);
        setBusy('');
      }
    }
  }

  async function onGoogleHere() {
    abandonGoogle();
    try {
      await signInWithRedirect(firebaseAuth, new GoogleAuthProvider());
    } catch (err) {
      setBusy('');
      fail('google', err, 'auth_failed', authErrorMessage(err, 'Google sign-in failed.'));
    }
  }

  /** A phone said yes: the same account, signed in here. Rejects when the token is not accepted, so a new code is fetched. */
  async function onPhone(customToken) {
    abandonGoogle();
    signingHere = true;
    try {
      await signInWithCustomToken(firebaseAuth, customToken);
      trackJourney('signin_completed', { type: 'phone' });
      finish(safeFrom, { flight: true });
    } catch (err) {
      signingHere = false;
      fail('phone', err, 'auth_failed', authErrorMessage(err, 'Sign in failed.'));
      throw err;
    }
  }

  const blockedMs = () => resendCooldownRemainingMs(resendReadyAt(), now());

  const signup = () => mode() === 'signup';
  const say = () => (error() ? { text: error(), bad: true } : (notice() ? { text: notice() } : null));
  const field = (name) => ['as-field', { 'is-bad': shaking().includes(name) }];

  // What the gold half is. Changing between sign in and create account leaves it, and its code, alone.
  const half = createMemo(() => ({ pending: 'mail', verifying: 'tick' }[mode()] || (handheld() ? '' : 'phone')));

  function side() {
    const kind = half();
    if (!kind) return null;
    return kind === 'phone'
      ? <PhoneSignIn active={!finished()} onToken={onPhone} />
      : <div class="as-phone as-letter"><span><AuthIcon name={kind} /></span></div>;
  }

  return (
    <AuthStage ref={(made) => { stage = made; }} say={say()} shy={shy()} side={side()}>
      <Switch>
        <Match when={mode() === 'pending'}>
          <div class="as-form as-wait">
            <h1>Check your email</h1>
            <p>We sent a link to <strong>{pendingEmail() || 'your email'}</strong>. Open it to finish your account.</p>
            <p class="as-small">The link is valid for one hour and only works on a Pokoin domain.</p>
            <button class="as-go as-wide" type="button" disabled={Boolean(busy()) || blockedMs() > 0} onClick={onResend}>
              {blockedMs() > 0
                ? `Resend available in ${Math.ceil(blockedMs() / 1000)}s`
                : (busy() ? 'Resending…' : 'Resend verification email')}
            </button>
            <button class="as-plain" type="button" onClick={() => switchMode('signup')}>Use a different email</button>
            <button class="as-plain" type="button" onClick={() => switchMode('login')}>Back to sign in</button>
          </div>
        </Match>
        <Match when={mode() === 'verifying'}>
          <div class="as-form as-wait" role="status">
            <h1>Verifying your email</h1>
            <p>One moment, your account is being activated.</p>
          </div>
        </Match>
        <Match when={true}>
          <form class="as-form" onSubmit={onEmail}>
            <h1 class="sr-only">{signup() ? 'Create account' : 'Sign in'}</h1>
            <div class={['as-seg', { 'is-up': signup() }]}>
              <u />
              <button type="button" aria-pressed={signup() ? 'false' : 'true'} aria-label="Sign in" title="Sign in" onClick={() => switchMode('login')}><AuthIcon name="enter" /></button>
              <button type="button" aria-pressed={signup() ? 'true' : 'false'} aria-label="Create account" title="Create account" onClick={() => switchMode('signup')}><AuthIcon name="join" /></button>
            </div>
            <div class="as-pair">
              <div class={['as-tile', { 'is-busy': busy() === 'google' }]}>
                <button type="button" aria-label="Continue with Google" title="Continue with Google" onClick={onGoogle}><GoogleMark /></button>
                <Show when={googleSlow()}>
                  <button class="as-here" type="button" aria-label="Continue with Google in this tab" title="Continue with Google in this tab" onClick={onGoogleHere}><AuthIcon name="tab" /></button>
                </Show>
              </div>
              <a class="as-tile as-wallet" href="/wallet" aria-label="Continue with wallet" title="Continue with wallet"><AuthIcon name="wallet" /></a>
            </div>
            <div class="as-wave" aria-hidden="true">
              <For each={GAME_MARKS}>{(mark, i) => <i style={{ '--k': i(), '--q': `url(${authAsset(`games/${mark}.svg`)})` }} />}</For>
            </div>
            <Show when={signup()}>
              <label class={field('username')} style={{ '--k': 'var(--as-gold)' }}>
                <span><AuthIcon name="person" /></span>
                <input aria-label="Username" title="Username" value={username()} onInput={(event) => setUsername(event.target.value)} autocomplete="nickname" />
              </label>
            </Show>
            <label class={field('email')} style={{ '--k': 'var(--as-sky)' }}>
              <span><AuthIcon name="at" /></span>
              <input type="email" aria-label="Email" title="Email" value={email()} onInput={(event) => setEmail(event.target.value)} autocomplete="email" required />
            </label>
            <label class={field('password')} style={{ '--k': 'var(--as-amber)' }}>
              <span><AuthIcon name="lock" /></span>
              <input
                type={showPassword() ? 'text' : 'password'}
                aria-label="Password"
                title="Password"
                value={password()}
                onInput={(event) => setPassword(event.target.value)}
                onFocus={() => setShy(true)}
                onBlur={() => setShy(false)}
                autocomplete={signup() ? 'new-password' : 'current-password'}
                required
              />
              <button type="button" aria-label={showPassword() ? 'Hide password' : 'Show password'} title={showPassword() ? 'Hide password' : 'Show password'} onClick={() => setShowPassword((on) => !on)}>
                <AuthIcon name={showPassword() ? 'eyeOff' : 'eye'} />
              </button>
            </label>
            <button class={['as-go', { 'is-busy': busy() === 'email', 'is-done': finished() }]} type="submit" disabled={busy() === 'email' || finished()} aria-label={signup() ? 'Create account' : 'Sign in'} title={signup() ? 'Create account' : 'Sign in'}>
              <AuthIcon name={finished() ? 'tick' : 'go'} />
              <span class="as-dots"><i style={{ '--k': 0 }} /><i style={{ '--k': 1 }} /><i style={{ '--k': 2 }} /></span>
            </button>
          </form>
        </Match>
      </Switch>
    </AuthStage>
  );
}
