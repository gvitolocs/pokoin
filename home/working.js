// /working maintenance page. Loaded as <script src="/home/working.js" defer> so
// the CSP (script-src 'self', docs/WEB_HOST.md) needs no inline script hash.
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
  function reset() {
    btn.disabled = false;
    secs = 20;
    statusEl.textContent = 'Checking status in ' + secs + 's…';
    fillEl.style.animation = 'none';
    fillEl.offsetHeight;
    fillEl.style.animation = '';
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
