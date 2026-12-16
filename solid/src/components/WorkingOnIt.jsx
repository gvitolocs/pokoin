import { createSignal, onCleanup, onSettled } from 'solid-js';
import { publicApiUrl } from '@market/extension-auth-bridge.js';
import { WORKING_MESSAGE } from '@market/working-page.js';

const POLL_SECONDS = 20;

/**
 * Branded maintenance / offline screen with a seamless GPU-composited Poko Vault
 * Conveyor & Holo Scanner animation loop (100% inline SVG — works even offline).
 * Polls /api/healthz every 20s and reloads once the API recovers (unless preview=true).
 */
export default function WorkingOnIt(props) {
  const initialOffline = () => (
    props.mode === 'offline'
    || (typeof navigator !== 'undefined' && navigator.onLine === false)
  );
  const [offline, setOffline] = createSignal(initialOffline());
  const [secondsLeft, setSecondsLeft] = createSignal(POLL_SECONDS);
  const [checking, setChecking] = createSignal(false);
  const [checkNote, setCheckNote] = createSignal('');
  const [barCycle, setBarCycle] = createSignal(0);

  async function runCheck() {
    if (typeof navigator !== 'undefined' && navigator.onLine === false) {
      setOffline(true);
      setCheckNote('Still offline — waiting for network…');
      return;
    }
    setChecking(true);
    setCheckNote('Checking Pokoin status…');
    try {
      const response = await fetch(publicApiUrl('/api/healthz'), {
        cache: 'no-store',
        headers: { Accept: 'application/json' },
      });
      if (response.ok) {
        if (props.preview) {
          setCheckNote('API is online (preview mode).');
        } else {
          window.location.reload();
          return;
        }
      } else {
        setCheckNote('');
      }
    } catch (_) {
      setCheckNote('');
    } finally {
      setChecking(false);
      setSecondsLeft(POLL_SECONDS);
      setBarCycle((n) => n + 1);
    }
  }

  onSettled(() => {
    document.title = `${WORKING_MESSAGE} · Pokoin`;
    const onOffline = () => { setOffline(true); setCheckNote(''); };
    const onOnline = () => {
      setOffline(props.mode === 'offline');
      if (!props.preview) runCheck();
    };
    window.addEventListener('offline', onOffline);
    window.addEventListener('online', onOnline);
    const tick = setInterval(() => {
      if (offline()) return;
      const next = secondsLeft() - 1;
      if (next <= 0) {
        if (props.preview) {
          setSecondsLeft(POLL_SECONDS);
          setBarCycle((n) => n + 1);
        } else {
          runCheck();
        }
      } else {
        setSecondsLeft(next);
      }
    }, 1000);
    onCleanup(() => {
      clearInterval(tick);
      window.removeEventListener('offline', onOffline);
      window.removeEventListener('online', onOnline);
    });
  });

  const badgeText = () => (offline() ? 'OFFLINE · WAITING FOR CONNECTION' : 'MAINTENANCE · RECONNECTING');
  const subtitle = () => (
    offline()
      ? 'Your connection dropped. We’ll reconnect automatically as soon as your network is back.'
      : 'Pokoin is briefly offline for maintenance. Your collection, binders, and orders are completely safe.'
  );
  const statusLine = () => {
    if (checkNote()) return checkNote();
    if (offline()) return 'Waiting for network connection…';
    return `Checking status in ${secondsLeft()}s…`;
  };

  return (
    <main class="working-on-it" role="status" aria-live="polite">
      <section class="wm-card">
        <span class="wm-pill">
          <span class="wm-dot" />
          <span>{badgeText()}</span>
        </span>

        <svg class="wm-scene" viewBox="0 0 420 206" fill="none" xmlns="http://www.w3.org/2000/svg" aria-hidden="true">
          <defs>
            <linearGradient id="wm-bg-spa" x1="0" y1="0" x2="420" y2="206" gradientUnits="userSpaceOnUse">
              <stop offset="0" stop-color="#171425" />
              <stop offset="1" stop-color="#0a0912" />
            </linearGradient>
            <radialGradient id="wm-glow-spa" cx="56%" cy="46%" r="52%">
              <stop offset="0" stop-color="#ffd33d" stop-opacity="0.24" />
              <stop offset="0.5" stop-color="#5bbad5" stop-opacity="0.09" />
              <stop offset="1" stop-color="#0a0912" stop-opacity="0" />
            </radialGradient>
            <linearGradient id="wm-beam-spa" x1="252" y1="40" x2="252" y2="152" gradientUnits="userSpaceOnUse">
              <stop offset="0" stop-color="#5bbad5" stop-opacity="0.48" />
              <stop offset="0.55" stop-color="#ffd33d" stop-opacity="0.22" />
              <stop offset="1" stop-color="#ffd33d" stop-opacity="0" />
            </linearGradient>
            <linearGradient id="wm-gold-spa" x1="0" y1="0" x2="1" y2="1">
              <stop offset="0" stop-color="#ffe680" />
              <stop offset="1" stop-color="#f5b800" />
            </linearGradient>
            <linearGradient id="wm-rail-spa" x1="0" y1="0" x2="0" y2="1">
              <stop offset="0" stop-color="#252236" />
              <stop offset="1" stop-color="#13111e" />
            </linearGradient>
            <pattern id="wm-grid-spa" width="22" height="22" patternUnits="userSpaceOnUse">
              <path d="M22 0H0V22" stroke="#ffd33d" stroke-opacity="0.09" stroke-width="1" />
            </pattern>
            <clipPath id="wm-belt-clip-spa">
              <rect x="116" y="46" width="286" height="114" rx="10" />
            </clipPath>
          </defs>

          <rect x="1" y="1" width="418" height="204" rx="16" fill="url(#wm-bg-spa)" stroke="rgba(255,255,255,0.09)" />
          <rect x="2" y="2" width="416" height="202" rx="15" fill="url(#wm-grid-spa)" />
          <rect x="2" y="2" width="416" height="202" rx="15" fill="url(#wm-glow-spa)" />

          <path d="M188 18H316C322.6 18 328 23.4 328 30V42H176V30C176 23.4 181.4 18 188 18Z" fill="#1d1a2c" stroke="rgba(255,211,61,0.38)" stroke-width="1.5" />
          <rect x="196" y="34" width="112" height="5" rx="2.5" fill="url(#wm-gold-spa)" />
          <circle class="wm-led" cx="194" cy="27" r="3" fill="#5bbad5" />
          <circle class="wm-led wm-led-2" cx="206" cy="27" r="3" fill="#ffd33d" />
          <rect x="234" y="24" width="76" height="6" rx="3" fill="rgba(255,255,255,0.08)" />

          <polygon class="wm-cone" points="200,39 304,39 332,152 172,152" fill="url(#wm-beam-spa)" />
          <line class="wm-laser" x1="186" y1="92" x2="318" y2="92" stroke="#7dd3fc" stroke-width="2" stroke-linecap="round" opacity="0.85" />

          <g clip-path="url(#wm-belt-clip-spa)">
            <g class="wm-cards">
              {[120, 208, 296, 384, 472].map((x, idx) => (
                idx % 2 === 0 ? (
                  <g transform={`translate(${x}, 74)`}>
                    <rect width="58" height="78" rx="7" fill="#171424" stroke="#ffd33d" stroke-width="1.8" />
                    <rect x="6" y="6" width="46" height="34" rx="4" fill="#2a2146" />
                    <circle cx="29" cy="23" r="10" fill="#ffd33d" fill-opacity="0.28" />
                    <polygon points="29,14 33,21 40,23 33,26 29,33 25,26 18,23 25,21" fill="#ffd33d" />
                    <rect x="6" y="47" width="32" height="4" rx="2" fill="rgba(255,255,255,0.55)" />
                    <rect x="6" y="55" width="44" height="3" rx="1.5" fill="rgba(255,255,255,0.2)" />
                    <rect x="6" y="63" width="22" height="3" rx="1.5" fill="#ffd33d" fill-opacity="0.65" />
                  </g>
                ) : (
                  <g transform={`translate(${x}, 74)`}>
                    <rect width="58" height="78" rx="7" fill="#151829" stroke="#5bbad5" stroke-width="1.8" />
                    <rect x="6" y="6" width="46" height="34" rx="4" fill="#162d47" />
                    <circle cx="29" cy="23" r="10" fill="#5bbad5" fill-opacity="0.28" />
                    <path d="M29 14L37 23L29 32L21 23Z" fill="#7dd3fc" />
                    <rect x="6" y="47" width="36" height="4" rx="2" fill="rgba(255,255,255,0.55)" />
                    <rect x="6" y="55" width="42" height="3" rx="1.5" fill="rgba(255,255,255,0.2)" />
                    <rect x="6" y="63" width="24" height="3" rx="1.5" fill="#5bbad5" fill-opacity="0.75" />
                  </g>
                )
              ))}
            </g>
          </g>

          <rect x="118" y="156" width="282" height="22" rx="11" fill="url(#wm-rail-spa)" stroke="rgba(255,211,61,0.35)" stroke-width="1.4" />
          <g class="wm-rollers" fill="#ffd33d" fill-opacity="0.55">
            {[136, 172, 208, 244, 280, 316, 352, 384].map((cx) => <circle cx={cx} cy="167" r="4" />)}
          </g>

          <g class="wm-sp wm-sp1"><path d="M226 56L228.5 61.5L234 64L228.5 66.5L226 72L223.5 66.5L218 64L223.5 61.5Z" fill="#ffe680" /></g>
          <g class="wm-sp wm-sp2"><path d="M286 48L288 52L292 54L288 56L286 60L284 56L280 54L284 52Z" fill="#7dd3fc" /></g>
          <g class="wm-sp wm-sp3"><path d="M322 68L323.8 71.8L327.6 73.6L323.8 75.4L322 79.2L320.2 75.4L316.4 73.6L320.2 71.8Z" fill="#ffd33d" /></g>

          <rect x="22" y="156" width="84" height="22" rx="8" fill="#1d1a2c" stroke="rgba(255,211,61,0.3)" stroke-width="1.4" />
          <rect x="36" y="164" width="56" height="5" rx="2.5" fill="rgba(255,211,61,0.22)" />

          <g class="wm-poko" transform="translate(26, 78)">
            <ellipse cx="38" cy="76" rx="24" ry="5" fill="#000" fill-opacity="0.5" />
            <rect x="20" y="10" width="36" height="6" fill="#0a1030" />
            <rect x="14" y="16" width="48" height="6" fill="#0a1030" />
            <rect x="8" y="22" width="60" height="30" fill="#0a1030" />
            <rect x="14" y="52" width="48" height="6" fill="#0a1030" />
            <rect x="20" y="58" width="36" height="6" fill="#0a1030" />
            <rect x="2" y="34" width="8" height="10" fill="#0a1030" />
            <rect x="66" y="34" width="8" height="10" fill="#0a1030" />
            <rect x="4" y="36" width="6" height="6" fill="#ffd33d" />
            <rect x="66" y="36" width="6" height="6" fill="#ffd33d" />
            <rect x="18" y="64" width="12" height="10" fill="#0a1030" />
            <rect x="46" y="64" width="12" height="10" fill="#0a1030" />
            <rect x="20" y="64" width="8" height="7" fill="#f5b800" />
            <rect x="48" y="64" width="8" height="7" fill="#f5b800" />
            <rect x="20" y="16" width="36" height="42" fill="#ffd33d" />
            <rect x="14" y="22" width="48" height="30" fill="#ffd33d" />
            <rect x="22" y="18" width="22" height="5" fill="#fff2a6" />
            <rect x="16" y="23" width="6" height="12" fill="#ffe680" />
            <rect x="20" y="52" width="36" height="6" fill="#f5b800" />
            <g class="wm-eyes">
              <rect x="24" y="30" width="6" height="10" fill="#0a1030" />
              <rect x="46" y="30" width="6" height="10" fill="#0a1030" />
              <rect x="25" y="31" width="2" height="3" fill="#fff" />
              <rect x="47" y="31" width="2" height="3" fill="#fff" />
            </g>
            <rect x="33" y="42" width="10" height="4" fill="#0a1030" />
            <rect x="30" y="39" width="3" height="3" fill="#0a1030" />
            <rect x="43" y="39" width="3" height="3" fill="#0a1030" />
            <rect x="18" y="4" width="40" height="8" rx="3" fill="#ffd33d" stroke="#0a1030" stroke-width="2.5" />
            <rect x="14" y="10" width="48" height="4" rx="2" fill="#f5b800" stroke="#0a1030" stroke-width="2" />
          </g>
        </svg>

        <h1>{WORKING_MESSAGE}</h1>
        <p class="wm-sub">{subtitle()}</p>

        <div class="wm-meter-wrap">
          <div class="wm-meter-top">
            <span>{statusLine()}</span>
            <button type="button" class="wm-btn" disabled={checking()} onClick={runCheck}>
              {checking() ? 'Checking…' : 'Check now'}
            </button>
          </div>
          <div class="wm-bar">
            <div class="wm-bar-fill" data-cycle={barCycle()} style={{ width: `${Math.max(4, ((POLL_SECONDS - secondsLeft()) / POLL_SECONDS) * 100)}%` }} />
          </div>
        </div>

        <div class="wm-stats">
          <div class="wm-stat is-ok"><span>Vault</span><strong>Protected</strong></div>
          <div class="wm-stat is-ok"><span>Binders &amp; Orders</span><strong>Safe</strong></div>
          <div class="wm-stat is-sync"><span>Live Market</span><strong>{offline() ? 'Waiting…' : 'Syncing…'}</strong></div>
        </div>

        <p class="wm-brand">POKOIN</p>
      </section>
    </main>
  );
}
