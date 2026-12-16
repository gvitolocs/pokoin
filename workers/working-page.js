/** Branded downtime / maintenance page with seamless inline SVG animation loop. Never leak Cloudflare Tunnel / 1033 copy. */

export const WORKING_MESSAGE = 'We are working on a solution.';
export const WORKING_GIF_URL = 'https://pokoin.com/home/working.gif';
export const TUNNEL_RE = /cloudflare tunnel|error code:\s*1033|unable to reach it/i;
export const POKO_MASCOT_DATA_URI = 'data:image/png;base64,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';

export function isOriginDownStatus(status) {
  const code = Number(status);
  return code === 530 || (code >= 520 && code <= 527);
}

export function isTunnelHtml(text) {
  return TUNNEL_RE.test(String(text || ''));
}

export function wantsWorkingHtml(request) {
  let pathname = '/';
  try {
    pathname = new URL(request.url).pathname || '/';
  } catch (_) {
    pathname = '/';
  }
  if (
    pathname.startsWith('/api/')
    || pathname === '/healthz'
    || pathname === '/health'
    || pathname === '/robots.txt'
    || pathname === '/sitemap.xml'
    || /^\/sitemap-[a-z0-9-]+\.xml$/i.test(pathname)
  ) {
    return false;
  }
  if (/\.(jpg|jpeg|png|webp|gif|svg|ico|woff2?|js|css|json|map|xml)(\?|$)/i.test(pathname)) {
    return false;
  }
  const dest = String(request.headers.get('Sec-Fetch-Dest') || '').toLowerCase();
  if (dest === 'document' || dest === 'iframe' || dest === 'embed' || dest === 'frame') {
    return true;
  }
  const accept = String(request.headers.get('Accept') || '');
  if (accept.includes('application/json') && !accept.includes('text/html')) {
    return false;
  }
  if (accept.includes('image/') && !accept.includes('text/html')) {
    return false;
  }
  return accept.includes('text/html') || dest === '' || dest === 'empty';
}

export const VAULT_LOOP_SVG = `<svg class="wm-scene" viewBox="0 0 420 206" fill="none" xmlns="http://www.w3.org/2000/svg" aria-hidden="true">
  <defs>
    <linearGradient id="wm-bg" x1="0" y1="0" x2="420" y2="206" gradientUnits="userSpaceOnUse">
      <stop offset="0" stop-color="#171425"/>
      <stop offset="1" stop-color="#0a0912"/>
    </linearGradient>
    <radialGradient id="wm-glow" cx="56%" cy="46%" r="52%">
      <stop offset="0" stop-color="#ffd33d" stop-opacity="0.24"/>
      <stop offset="0.5" stop-color="#5bbad5" stop-opacity="0.09"/>
      <stop offset="1" stop-color="#0a0912" stop-opacity="0"/>
    </radialGradient>
    <linearGradient id="wm-beam" x1="252" y1="40" x2="252" y2="152" gradientUnits="userSpaceOnUse">
      <stop offset="0" stop-color="#5bbad5" stop-opacity="0.48"/>
      <stop offset="0.55" stop-color="#ffd33d" stop-opacity="0.22"/>
      <stop offset="1" stop-color="#ffd33d" stop-opacity="0"/>
    </linearGradient>
    <linearGradient id="wm-gold" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#ffe680"/>
      <stop offset="1" stop-color="#f5b800"/>
    </linearGradient>
    <linearGradient id="wm-rail" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="#252236"/>
      <stop offset="1" stop-color="#13111e"/>
    </linearGradient>
    <pattern id="wm-grid" width="22" height="22" patternUnits="userSpaceOnUse">
      <path d="M22 0H0V22" stroke="#ffd33d" stroke-opacity="0.09" stroke-width="1"/>
    </pattern>
    <clipPath id="wm-belt-clip">
      <rect x="116" y="46" width="286" height="114" rx="10"/>
    </clipPath>
  </defs>

  <rect x="1" y="1" width="418" height="204" rx="16" fill="url(#wm-bg)" stroke="rgba(255,255,255,0.09)"/>
  <rect x="2" y="2" width="416" height="202" rx="15" fill="url(#wm-grid)"/>
  <rect x="2" y="2" width="416" height="202" rx="15" fill="url(#wm-glow)"/>

  <!-- Overhead Holo Scanner Arch -->
  <path d="M188 18H316C322.6 18 328 23.4 328 30V42H176V30C176 23.4 181.4 18 188 18Z" fill="#1d1a2c" stroke="rgba(255,211,61,0.38)" stroke-width="1.5"/>
  <rect x="196" y="34" width="112" height="5" rx="2.5" fill="url(#wm-gold)"/>
  <circle class="wm-led" cx="194" cy="27" r="3" fill="#5bbad5"/>
  <circle class="wm-led wm-led-2" cx="206" cy="27" r="3" fill="#ffd33d"/>
  <rect x="234" y="24" width="76" height="6" rx="3" fill="rgba(255,255,255,0.08)"/>

  <!-- Scanner Light Cone -->
  <polygon class="wm-cone" points="200,39 304,39 332,152 172,152" fill="url(#wm-beam)"/>
  <line class="wm-laser" x1="186" y1="92" x2="318" y2="92" stroke="#7dd3fc" stroke-width="2" stroke-linecap="round" opacity="0.85"/>

  <!-- Endless Seamless Collector Card Conveyor (repeat period = 176px) -->
  <g clip-path="url(#wm-belt-clip)">
    <g class="wm-cards">
      <!-- Card 1 (Gold Rare) -->
      <g transform="translate(120, 74)">
        <rect width="58" height="78" rx="7" fill="#171424" stroke="#ffd33d" stroke-width="1.8"/>
        <rect x="6" y="6" width="46" height="34" rx="4" fill="#2a2146"/>
        <circle cx="29" cy="23" r="10" fill="#ffd33d" fill-opacity="0.28"/>
        <polygon points="29,14 33,21 40,23 33,26 29,33 25,26 18,23 25,21" fill="#ffd33d"/>
        <rect x="6" y="47" width="32" height="4" rx="2" fill="rgba(255,255,255,0.55)"/>
        <rect x="6" y="55" width="44" height="3" rx="1.5" fill="rgba(255,255,255,0.2)"/>
        <rect x="6" y="63" width="22" height="3" rx="1.5" fill="#ffd33d" fill-opacity="0.65"/>
      </g>
      <!-- Card 2 (Sapphire Holo) -->
      <g transform="translate(208, 74)">
        <rect width="58" height="78" rx="7" fill="#151829" stroke="#5bbad5" stroke-width="1.8"/>
        <rect x="6" y="6" width="46" height="34" rx="4" fill="#162d47"/>
        <circle cx="29" cy="23" r="10" fill="#5bbad5" fill-opacity="0.28"/>
        <path d="M29 14L37 23L29 32L21 23Z" fill="#7dd3fc"/>
        <rect x="6" y="47" width="36" height="4" rx="2" fill="rgba(255,255,255,0.55)"/>
        <rect x="6" y="55" width="42" height="3" rx="1.5" fill="rgba(255,255,255,0.2)"/>
        <rect x="6" y="63" width="24" height="3" rx="1.5" fill="#5bbad5" fill-opacity="0.75"/>
      </g>
      <!-- Card 3 (Gold Rare duplicate for seamless loop +176) -->
      <g transform="translate(296, 74)">
        <rect width="58" height="78" rx="7" fill="#171424" stroke="#ffd33d" stroke-width="1.8"/>
        <rect x="6" y="6" width="46" height="34" rx="4" fill="#2a2146"/>
        <circle cx="29" cy="23" r="10" fill="#ffd33d" fill-opacity="0.28"/>
        <polygon points="29,14 33,21 40,23 33,26 29,33 25,26 18,23 25,21" fill="#ffd33d"/>
        <rect x="6" y="47" width="32" height="4" rx="2" fill="rgba(255,255,255,0.55)"/>
        <rect x="6" y="55" width="44" height="3" rx="1.5" fill="rgba(255,255,255,0.2)"/>
        <rect x="6" y="63" width="22" height="3" rx="1.5" fill="#ffd33d" fill-opacity="0.65"/>
      </g>
      <!-- Card 4 (Sapphire Holo duplicate for seamless loop +176) -->
      <g transform="translate(384, 74)">
        <rect width="58" height="78" rx="7" fill="#151829" stroke="#5bbad5" stroke-width="1.8"/>
        <rect x="6" y="6" width="46" height="34" rx="4" fill="#162d47"/>
        <circle cx="29" cy="23" r="10" fill="#5bbad5" fill-opacity="0.28"/>
        <path d="M29 14L37 23L29 32L21 23Z" fill="#7dd3fc"/>
        <rect x="6" y="47" width="36" height="4" rx="2" fill="rgba(255,255,255,0.55)"/>
        <rect x="6" y="55" width="42" height="3" rx="1.5" fill="rgba(255,255,255,0.2)"/>
        <rect x="6" y="63" width="24" height="3" rx="1.5" fill="#5bbad5" fill-opacity="0.75"/>
      </g>
      <!-- Card 5 (Leading wrap-around card) -->
      <g transform="translate(472, 74)">
        <rect width="58" height="78" rx="7" fill="#171424" stroke="#ffd33d" stroke-width="1.8"/>
        <rect x="6" y="6" width="46" height="34" rx="4" fill="#2a2146"/>
        <circle cx="29" cy="23" r="10" fill="#ffd33d" fill-opacity="0.28"/>
        <polygon points="29,14 33,21 40,23 33,26 29,33 25,26 18,23 25,21" fill="#ffd33d"/>
        <rect x="6" y="47" width="32" height="4" rx="2" fill="rgba(255,255,255,0.55)"/>
        <rect x="6" y="55" width="44" height="3" rx="1.5" fill="rgba(255,255,255,0.2)"/>
        <rect x="6" y="63" width="22" height="3" rx="1.5" fill="#ffd33d" fill-opacity="0.65"/>
      </g>
    </g>
  </g>

  <!-- Conveyor Belt Rail + Moving Rollers -->
  <rect x="118" y="156" width="282" height="22" rx="11" fill="url(#wm-rail)" stroke="rgba(255,211,61,0.35)" stroke-width="1.4"/>
  <g class="wm-rollers" fill="#ffd33d" fill-opacity="0.55">
    <circle cx="136" cy="167" r="4"/>
    <circle cx="172" cy="167" r="4"/>
    <circle cx="208" cy="167" r="4"/>
    <circle cx="244" cy="167" r="4"/>
    <circle cx="280" cy="167" r="4"/>
    <circle cx="316" cy="167" r="4"/>
    <circle cx="352" cy="167" r="4"/>
    <circle cx="384" cy="167" r="4"/>
  </g>

  <!-- Sparkle Glints above Scanner -->
  <g class="wm-sp wm-sp1"><path d="M226 56L228.5 61.5L234 64L228.5 66.5L226 72L223.5 66.5L218 64L223.5 61.5Z" fill="#ffe680"/></g>
  <g class="wm-sp wm-sp2"><path d="M286 48L288 52L292 54L288 56L286 60L284 56L280 54L284 52Z" fill="#7dd3fc"/></g>
  <g class="wm-sp wm-sp3"><path d="M322 68L323.8 71.8L327.6 73.6L323.8 75.4L322 79.2L320.2 75.4L316.4 73.6L320.2 71.8Z" fill="#ffd33d"/></g>

  <!-- Poko Desk Pedestal -->
  <rect x="22" y="156" width="84" height="22" rx="8" fill="#1d1a2c" stroke="rgba(255,211,61,0.3)" stroke-width="1.4"/>
  <rect x="36" y="164" width="56" height="5" rx="2.5" fill="rgba(255,211,61,0.22)"/>

  <!-- Official Poko Mascot (inline base64 PNG — zero external network requests) -->
  <ellipse class="wm-poko-shadow" cx="64" cy="156" rx="24" ry="4" fill="#000" fill-opacity="0.52"/>
  <g class="wm-poko" transform="translate(25, 83)">
    <image class="wm-poko-img" href="${POKO_MASCOT_DATA_URI}" x="0" y="0" width="78" height="72" preserveAspectRatio="xMidYMid meet"/>
  </g>
</svg>`;

export function workingPageHtml({ mode = 'maintenance' } = {}) {
  const isOffline = mode === 'offline';
  const badge = isOffline ? 'OFFLINE · WAITING FOR CONNECTION' : 'MAINTENANCE · RECONNECTING';
  const subtitle = isOffline
    ? 'Your connection dropped. We will reconnect automatically as soon as your network is back.'
    : 'Pokoin is briefly offline for maintenance. Your collection, binders, and orders are completely safe.';
  return `<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>${WORKING_MESSAGE} · Pokoin</title>
  <meta name="robots" content="noindex">
  <meta name="theme-color" content="#000000">
  <style>
    :root {
      --bg: #000;
      --surface: #14121c;
      --text: #fff;
      --muted: #9d9aa4;
      --yellow: #ffd33d;
      --cyan: #5bbad5;
      --ok: #34d399;
      --font: Geist, ui-sans-serif, system-ui, -apple-system, sans-serif;
      --mono: "Geist Mono", ui-monospace, SFMono-Regular, Menlo, monospace;
    }
    * { box-sizing: border-box; }
    html, body {
      margin: 0;
      min-height: 100%;
      background:
        radial-gradient(circle at 22% 18%, rgba(255, 211, 61, 0.08), transparent 45%),
        radial-gradient(circle at 80% 82%, rgba(91, 186, 213, 0.08), transparent 46%),
        #000;
      color: var(--text);
      font-family: var(--font);
    }
    main {
      min-height: 100vh;
      min-height: 100dvh;
      display: grid;
      place-items: center;
      padding: 1.5rem;
    }
    .wm-card {
      width: 100%;
      max-width: 560px;
      padding: clamp(1.35rem, 3.6vw, 2.25rem);
      border-radius: 1.25rem;
      border: 1px solid rgba(255, 255, 255, 0.09);
      background: linear-gradient(180deg, rgba(22, 20, 28, 0.96), rgba(11, 10, 16, 0.98));
      box-shadow: 0 28px 80px rgba(0, 0, 0, 0.72), 0 0 0 1px rgba(255, 211, 61, 0.08);
      display: flex;
      flex-direction: column;
      align-items: center;
      text-align: center;
      gap: 1.15rem;
    }
    .wm-pill {
      display: inline-flex;
      align-items: center;
      gap: 0.5rem;
      padding: 0.32rem 0.75rem;
      border-radius: 999px;
      border: 1px solid rgba(255, 211, 61, 0.32);
      background: rgba(255, 211, 61, 0.09);
      color: var(--yellow);
      font-family: var(--mono);
      font-size: 0.7rem;
      font-weight: 600;
      letter-spacing: 0.1em;
    }
    .wm-dot {
      width: 8px;
      height: 8px;
      border-radius: 50%;
      background: var(--yellow);
      box-shadow: 0 0 10px var(--yellow);
      animation: wm-pulse 1.5s ease-in-out infinite;
    }
    .wm-scene {
      width: 100%;
      max-width: 440px;
      height: auto;
      display: block;
    }
    h1 {
      margin: 0;
      font-size: clamp(1.45rem, 3.4vw, 1.9rem);
      font-weight: 700;
      letter-spacing: -0.025em;
      line-height: 1.15;
    }
    .wm-sub {
      margin: 0;
      max-width: 42ch;
      color: var(--muted);
      font-size: 0.93rem;
      line-height: 1.55;
    }
    .wm-meter-wrap {
      width: 100%;
      display: flex;
      flex-direction: column;
      gap: 0.55rem;
      padding: 0.85rem 1rem;
      border-radius: 0.85rem;
      background: rgba(255, 255, 255, 0.03);
      border: 1px solid rgba(255, 255, 255, 0.07);
    }
    .wm-meter-top {
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 0.75rem;
      font-family: var(--mono);
      font-size: 0.76rem;
      font-variant-numeric: tabular-nums;
      color: var(--muted);
    }
    .wm-btn {
      appearance: none;
      border: 0;
      border-radius: 999px;
      padding: 0.44rem 0.95rem;
      background: linear-gradient(135deg, #ffe270, var(--yellow));
      color: #14121c;
      font: 600 0.8rem/1 var(--font);
      white-space: nowrap;
      flex: none;
      cursor: pointer;
      transition: transform 0.15s ease, filter 0.15s ease;
    }
    .wm-btn:hover { filter: brightness(1.06); transform: translateY(-1px); }
    .wm-btn:disabled { opacity: 0.6; cursor: wait; }
    .wm-bar {
      width: 100%;
      height: 5px;
      border-radius: 999px;
      background: rgba(255, 255, 255, 0.08);
      overflow: hidden;
    }
    .wm-bar-fill {
      height: 100%;
      width: 100%;
      border-radius: inherit;
      background: linear-gradient(90deg, var(--cyan), var(--yellow));
      transform-origin: left center;
      animation: wm-progress 20s linear infinite;
    }
    .wm-stats {
      width: 100%;
      display: grid;
      grid-template-columns: repeat(3, minmax(0, 1fr));
      gap: 0.55rem;
    }
    .wm-stat {
      padding: 0.6rem 0.5rem;
      border-radius: 0.7rem;
      background: rgba(255, 255, 255, 0.025);
      border: 1px solid rgba(255, 255, 255, 0.06);
      display: flex;
      flex-direction: column;
      gap: 0.2rem;
    }
    .wm-stat span {
      font-family: var(--mono);
      font-size: 0.62rem;
      letter-spacing: 0.08em;
      text-transform: uppercase;
      color: var(--muted);
    }
    .wm-stat strong {
      font-size: 0.78rem;
      font-weight: 600;
      color: var(--text);
    }
    .wm-stat.is-ok strong { color: var(--ok); }
    .wm-stat.is-sync strong { color: var(--yellow); }
    .wm-brand {
      margin: 0.15rem 0 0;
      font-family: var(--mono);
      font-size: 0.72rem;
      letter-spacing: 0.08em;
      color: rgba(157, 154, 164, 0.7);
    }
    /* Seamless 60 FPS GPU-composited SVG loops */
    .wm-cards { animation: wm-conveyor 4.2s linear infinite; }
    .wm-poko { animation: wm-bob 1.8s ease-in-out infinite; }
    .wm-poko-img { image-rendering: pixelated; image-rendering: crisp-edges; }
    .wm-poko-shadow { animation: wm-shadow 1.8s ease-in-out infinite; transform-origin: 64px 156px; }
    .wm-laser { animation: wm-scan 2.1s ease-in-out infinite; }
    .wm-cone { animation: wm-cone-pulse 2.1s ease-in-out infinite; }
    .wm-led { animation: wm-pulse 1.4s ease-in-out infinite; }
    .wm-led-2 { animation-delay: 0.7s; }
    .wm-sp { animation: wm-twinkle 2.1s ease-in-out infinite; }
    .wm-sp2 { animation-delay: 0.7s; }
    .wm-sp3 { animation-delay: 1.35s; }
    @keyframes wm-conveyor {
      from { transform: translateX(0); }
      to { transform: translateX(-176px); }
    }
    @keyframes wm-bob {
      0%, 100% { transform: translate(25px, 83px); }
      50% { transform: translate(25px, 76px); }
    }
    @keyframes wm-shadow {
      0%, 100% { transform: scaleX(1); opacity: 0.52; }
      50% { transform: scaleX(0.84); opacity: 0.34; }
    }
    @keyframes wm-scan {
      0%, 100% { transform: translateY(-28px); opacity: 0.35; }
      50% { transform: translateY(38px); opacity: 0.95; }
    }
    @keyframes wm-cone-pulse {
      0%, 100% { opacity: 0.62; }
      50% { opacity: 1; }
    }
    @keyframes wm-pulse {
      0%, 100% { opacity: 1; transform: scale(1); }
      50% { opacity: 0.45; transform: scale(0.86); }
    }
    @keyframes wm-twinkle {
      0%, 100% { opacity: 0.15; }
      50% { opacity: 0.95; }
    }
    @keyframes wm-progress {
      from { transform: scaleX(0.04); }
      to { transform: scaleX(1); }
    }
    @media (max-width: 520px) {
      .wm-stats { grid-template-columns: 1fr; }
      .wm-stat { flex-direction: row; justify-content: space-between; align-items: center; padding: 0.55rem 0.75rem; }
    }
    @media (prefers-reduced-motion: reduce) {
      .wm-cards, .wm-poko, .wm-poko-shadow, .wm-laser, .wm-cone, .wm-led, .wm-sp, .wm-dot, .wm-bar-fill {
        animation: none !important;
      }
    }
  </style>
</head>
<body>
  <main role="status" aria-live="polite">
    <section class="wm-card">
      <span class="wm-pill" id="wm-pill"><span class="wm-dot"></span><span id="wm-badge">${badge}</span></span>
      ${VAULT_LOOP_SVG}
      <h1>${WORKING_MESSAGE}</h1>
      <p class="wm-sub" id="wm-sub">${subtitle}</p>
      <div class="wm-meter-wrap">
        <div class="wm-meter-top">
          <span id="wm-status">Checking status in 20s…</span>
          <button type="button" class="wm-btn" id="wm-retry">Check now</button>
        </div>
        <div class="wm-bar"><div class="wm-bar-fill" id="wm-fill"></div></div>
      </div>
      <div class="wm-stats">
        <div class="wm-stat is-ok"><span>Vault</span><strong>Protected</strong></div>
        <div class="wm-stat is-ok"><span>Binders &amp; Orders</span><strong>Safe</strong></div>
        <div class="wm-stat is-sync"><span>Live Market</span><strong>Syncing…</strong></div>
      </div>
      <p class="wm-brand">POKOIN</p>
    </section>
  </main>
  <script>
    (function () {
      var secs = 20;
      var statusEl = document.getElementById('wm-status');
      var btn = document.getElementById('wm-retry');
      var badgeEl = document.getElementById('wm-badge');
      var subEl = document.getElementById('wm-sub');
      var fillEl = document.getElementById('wm-fill');
      function syncNet() {
        if (navigator.onLine === false) {
          badgeEl.textContent = 'OFFLINE · WAITING FOR CONNECTION';
          subEl.textContent = 'Your connection dropped. We will reconnect automatically as soon as your network is back.';
        } else {
          badgeEl.textContent = 'MAINTENANCE · RECONNECTING';
          subEl.textContent = 'Pokoin is briefly offline for maintenance. Your collection, binders, and orders are completely safe.';
        }
      }
      function checkNow() {
        if (navigator.onLine === false) {
          statusEl.textContent = 'Still offline — waiting for network…';
          return;
        }
        btn.disabled = true;
        statusEl.textContent = 'Checking Pokoin status…';
        fetch('/api/healthz', { cache: 'no-store', headers: { Accept: 'application/json' } })
          .then(function (r) { if (r.ok) location.reload(); else reset(); })
          .catch(reset);
      }
      function reset() {
        btn.disabled = false;
        secs = 20;
        statusEl.textContent = 'Checking status in ' + secs + 's…';
        if (fillEl) { fillEl.style.animation = 'none'; fillEl.offsetHeight; fillEl.style.animation = ''; }
      }
      btn.addEventListener('click', checkNow);
      window.addEventListener('online', function () { syncNet(); checkNow(); });
      window.addEventListener('offline', syncNet);
      syncNet();
      setInterval(function () {
        if (navigator.onLine === false) { statusEl.textContent = 'Waiting for network connection…'; return; }
        secs -= 1;
        if (secs <= 0) { checkNow(); }
        else { statusEl.textContent = 'Checking status in ' + secs + 's…'; }
      }, 1000);
    })();
  </script>
</body>
</html>`;
}

export function workingPageResponse(request, { gifUrl = WORKING_GIF_URL } = {}) {
  if (wantsWorkingHtml(request)) {
    return new Response(workingPageHtml({ gifUrl }), {
      status: 503,
      headers: {
        'content-type': 'text/html; charset=utf-8',
        'cache-control': 'no-store',
        'x-pokoin-working': '1',
      },
    });
  }
  return new Response(JSON.stringify({ error: WORKING_MESSAGE }), {
    status: 503,
    headers: {
      'content-type': 'application/json; charset=utf-8',
      'cache-control': 'no-store',
      'x-pokoin-working': '1',
    },
  });
}

export async function replaceIfOriginDown(request, response) {
  if (!response) {
    return workingPageResponse(request);
  }
  if (isOriginDownStatus(response.status)) {
    return workingPageResponse(request);
  }
  const type = String(response.headers.get('content-type') || '');
  if ((response.status === 502 || response.status === 503) && type.includes('text/html')) {
    const text = await response.clone().text();
    if (isTunnelHtml(text)) {
      return workingPageResponse(request);
    }
  }
  return response;
}

/** SPA shell when static assets are up. 52x / tunnel HTML stays the 503 working page. */
async function assetDocument(assets, request) {
  if (!assets?.fetch || !wantsWorkingHtml(request)) return null;
  try {
    const response = await assets.fetch(request);
    if (response && response.ok) {
      const headers = new Headers(response.headers);
      headers.set('x-pokoin-asset-fallback', '1');
      return new Response(response.body, {
        status: response.status,
        statusText: response.statusText,
        headers,
      });
    }
  } catch (_) {
    /* assets are down with the origin */
  }
  return null;
}

export async function fetchOriginOrWorking(request, pageRequest = request, options = {}) {
  const assets = options?.assets;
  let response;
  try {
    response = await fetch(request);
  } catch (_) {
    const soft = await assetDocument(assets, pageRequest);
    if (soft) return soft;
    return workingPageResponse(pageRequest);
  }
  if (isOriginDownStatus(response.status)) {
    const soft = await assetDocument(assets, pageRequest);
    if (soft) return soft;
    return workingPageResponse(pageRequest);
  }
  if (response.status >= 500) {
    const soft = await assetDocument(assets, pageRequest);
    if (soft) return soft;
  }
  return replaceIfOriginDown(pageRequest, response);
}
