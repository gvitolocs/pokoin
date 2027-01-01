# Pokoin Web Host Map (2026-10-04)

Live `pokoin.com` is Cloudflare Workers Static Assets (`pokoin-web`, version `81628312-3650-4644-bce6-53222d643f02` from `origin/main` 8bcdc56, 2026-10-04; previous `623887bb`). `scripts/with-cf-env wrangler deployments list --name pokoin-web` is authoritative; each deployment message names its `origin/main` SHA. Numeric short links (`/{id}`, `/{id}/{slug}`) are `_redirects` rules (one per leading digit, 302 to `/marketplace/en/cards/{id}`). There is no Worker script on ordinary page views. The browser calls `https://api.pokoin.com`. Card photos redirect to `cdn.pokoin.com`. The Pi website process is stopped.

## Deploying (2026-10-14)

Publish an exact `origin/main` commit on nezopt with `scripts/publish-web.sh`:

```bash
scripts/publish-web.sh                         # origin/main: build + upload both versions (no traffic)
scripts/publish-web.sh --promote <version-id>  # after checking the printed Version Preview URL
```

A shell on nezopt does not carry the Cloudflare variables; `scripts/with-cf-env <command>`
loads `~/.config/pokoin/cloudflare.env` for the one command. `scripts/publish-web.sh` loads
that file itself, so the `wrangler` steps below need no wrapper — a `wrangler` command typed
by hand does.

`WRANGLER=~/.npm/_npx/32026684e21afda6/node_modules/.bin/wrangler` picks the cached
wrangler (default: `wrangler` on PATH, else `npx wrangler@4`). `--build-only [<sha>]` builds
any commit into a temp dir and prints a `solid/scripts/preview.mjs --dist-web` command
for a local check. The script does these steps, in this order:

1. `git archive <sha>` into a temp dir (uploads require the commit to be on `origin/main`).
2. `scripts/build-web.sh` → `dist-web/`.
3. `node scripts/carry-web-release-chunks.mjs dist-web --release <sha>`: copies the
   `/market/s/*` chunks of every release that **stopped being the newest less than 24 hours
   ago** from `https://pokoin.com` into the upload, and never fewer than the last two however
   old they are (`--hours`, `--keep`). The two bounds — 60 releases and 8,000 carried files —
   apply past those last two and drop the oldest of the rest first; the step says what it
   dropped, and says so when the last two alone pass a bound and are carried anyway.
   `/market/release-chunks.json` lists the files each release owns and when it was uploaded,
   newest first, and the next deploy reads it from the live site, up to the first 500 rows of
   it; a release listed without an upload time — a manifest written before the time was
   recorded — counts as uploaded now, so nothing is dropped early. If the live site has no
   usable manifest (no file, an unreadable one, or one that lists no release — the first
   deploy with this step, or one published without it), the step crawls the live shell
   `/market/app` and the chunks it imports instead. A 404 for a listed file is skipped; any
   other error fails the deploy.
4. `node scripts/write-cloudflare-web-routing.mjs dist-web`: `_redirects`, `_headers`.
5. `node scripts/two-step-web-release.mjs check --dist dist-web --release <sha>`: which HTML files
   of the build name `/market/s/*` files, whether the release adds a file the live site lacks, and
   whether the live copy of each of those shells can be served under the new files. A shell that
   cannot be fetched, or that names a file the upload does not hold, stops the upload. The next
   section explains what it decides.
6. `wrangler versions upload -c wrangler.pokoin-web.jsonc --message "main <sha>"`, then — when step 5
   answered `files-version yes` — `swap --to live`, a second `versions upload --message "main <sha>
   files"`, and `swap --to build`. The final version is uploaded first on purpose:
   `scripts/auto-deploy-rust.sh` reads the first `Version ID:` and the first Version Preview URL of
   this output, and those have to be the version that takes traffic.
7. `--promote <final id>` runs `wrangler versions deploy <id>@100% --name pokoin-web -y`: for a build
   with a files version, that deploy of the files version, then `wait`, then this deploy of the final
   one; for a build without one, and for any older version, the single deploy it was before.

Rollback: `scripts/publish-web.sh --promote <previous version>` (`scripts/with-cf-env wrangler
deployments list --name pokoin-web` shows the history). One deploy, no wait: the older version has no
files version of its own, and needs none — it is what the edges already serve. The older version does
not have the newer release's chunks, so tabs opened on the newer release reload through
`chunk-reload.js` (below). The one exception to the carry rule follows from that: after a rollback,
the next publish carries the files of the version that is live then, so the release that was rolled
back from is not carried.

### Why the old chunks ship again

Every build renames the hashed chunks, and a Workers Static Assets version contains only
its own files. Before 2026-10-14, every deploy blanked pages for about 1–2 minutes (two
deploys that day): pokoin.com kept serving the previous HTML shell, which loaded
`/market/s/*` chunks the new version no longer had (404, "Failed to fetch dynamically
imported module"). Tabs left open on the old release hit the same 404 on their next lazy route.

- **The zone cache is not involved.** The zone has no Cache Rule for `pokoin.com`; the only
  rules are for `api.pokoin.com` / `api2.pokoin.com`. `cf-cache-status: HIT` also appears on
  `/market/app?<random>`, and the zone cache key includes the query string. That `HIT`
  comes from the Static Assets store. The old shell lives on while the new version
  propagates to the edges, and different requests from one page can reach different
  versions. `Cache-Control` cannot shorten that, so `no-store` or `s-maxage=0` on HTML
  would not help, and `no-store` would cost the back/forward cache. HTML stays
  `public, max-age=0, must-revalidate`.
- **Carrying the previous chunks** fixes the old-shell case and open tabs, for every release
  of the last 24 hours and at least the last two. A release is ~224 `/market/s/*` files today, so
  22 publishes in one day carry at most ~5,000 files, fewer where consecutive releases share
  chunks; past those last two the step bounds one upload at 60 releases and 8,000 carried files and
  drops the oldest of the rest, both far under the 20,000-files-per-version Static Assets limit the
  carry shares with every other file of the site. The time the manifest records is **taken when the
  carry step starts**, a few minutes before `wrangler versions upload`, and a version takes traffic
  only at the promote step, so a version promoted long after that time shortens the window of the
  release before it by the wait.
- **A missing chunk's 404 is cached for a year.** The `_headers` rule `/market/s/*` matches
  by path, not by status, so a 404 there also gets `max-age=31536000, immutable`, and
  browsers keep it. This can still happen when a new shell reaches an edge that is still
  on the old version. `market/public/chunk-reload.js` refetches the failed files with
  `cache: 'reload'` before it reloads (below). Since 2026-10-19 (approved by Giuseppe)
  a zone **Response Header Transform Rule** makes those 404s uncacheable: `(http.host eq
  "pokoin.com" and starts_with(http.request.uri.path, "/market/s/") and
  http.response.code eq 404)` → set `Cache-Control: no-store`. `www` 301s to the apex, so
  it needs no rule of its own. The rule also covers 404s that reach the Worker's
  `ASSETS.fetch` fallback (`not_found_handling: "none"`). Existing chunks keep
  `immutable`. Zone ruleset `2dc275a24e9e4dc0b53a66235667ea89` (phase
  `http_response_headers_transform`, the zone's only rule there), rule
  `e66a3507f0c14555bcdb19cdcb8cb2ae`. Check:

  ```bash
  curl -sI https://pokoin.com/market/s/missing-x.js | grep -i cache-control   # no-store
  ```

  Revert (credentials in nezopt `~/.config/pokoin/cloudflare.env`):

  ```bash
  set -a; . ~/.config/pokoin/cloudflare.env; set +a
  curl -sS -X DELETE -H "X-Auth-Email: $CLOUDFLARE_API_EMAIL" -H "X-Auth-Key: $CLOUDFLARE_API_KEY" \
    "https://api.cloudflare.com/client/v4/zones/$CLOUDFLARE_ZONE_ID/rulesets/2dc275a24e9e4dc0b53a66235667ea89/rules/e66a3507f0c14555bcdb19cdcb8cb2ae"
  ```

### The two steps (2026-12-30)

A promote moves every visitor to the new version at once, and for about a minute some edges are on it
while others are not. The carry and `chunk-reload.js` cover the direction the site used to break in:
an **old** shell asking for files the new version dropped. The other direction is not covered by
them: a **new** shell naming files that the version answering the second request of the same page
does not have. Over the missing files seen in that minute, almost all of them belong to the NEW
release — files that have never been live anywhere — so carrying old chunks forward cannot help.

One build is therefore uploaded as two versions (`scripts/two-step-web-release.mjs`, called by
`scripts/publish-web.sh`; the unit tests are `scripts/two-step-web-release.test.mjs`, the order tests
`scripts/publish-web-two-step.test.sh`):

| version | what it holds |
| --- | --- |
| final | the whole new build, exactly as before this change — the version the site ends on |
| files | the same files, but every HTML shell that names `/market/s/*` files is the shell live now |

`--promote <final id>` deploys the files version, waits, then deploys the final one. While the files
version is at 100% a visitor gets the pages they already had, with the new release's files answerable
under them, so no request can name a file no version serves. The files version adds no page and
changes no behaviour, which is what makes it safe to leave live for as long as the wait needs. Every
file that is not a chunk-naming shell — images, `_headers`, a new page that names no chunk — is the
new build's in both versions.

**Which shells.** No file name is hard-coded: `check` reads every `.html`/`.htm` file of `dist-web`
and keeps the ones that reference `/market/s/*` (four today: `index.html`, `landing.html`,
`market/index.html`, `market/app.html`; most generated set and product pages reference none). Each is
fetched from the live site at the public path Static Assets serves it at (`x/y.html` → `/x/y`,
`x/index.html` → `/x/`, `index.html` → `/`), with a `?cb=` so the answer is the live version's own.
Cloudflare's beacon — the inline script the edge adds before `</body>` of every HTML answer, [below](#the-window__cfcvparams-csp-violation-cloudflare-rum-beacon) — is removed from that answer before
anything is compared or stored (so a shell identical but for it counts as already served), and a live
shell still naming `/cdn-cgi/` or `__CF$` afterwards stops the upload. The upload is refused when

- a live shell cannot be fetched, or returns a body that names no `/market/s/*` file — that body is
  not the shell this site serves for the path, and swapping it in would ship a page that is not the
  site;
- a live shell names a `/market/s/*` file this upload does not hold. The files version is one of the
  new version ids, so it has to hold every file the shells it serves name; without this check a
  release that was only partly carried would move the 404s from the new files onto the old ones.
  (`scripts/carry-web-release-chunks.mjs` normally makes the check true by construction: it copies
  every file the live manifest lists, and a live shell can only name listed files.)
- this release **adds** a shell the live site has no answer for (a 404 at its public path): there is
  no live copy to reuse, so the publish stops rather than half-pair the build. A page this release
  genuinely adds is the one case where that is expected; `POKOIN_WEB_ALLOW_NEW_SHELL=1` keeps that
  page's build shell in the files version too and swaps every other one, which costs the new page the
  first-minute 404 this site had before the two steps and nothing else.

`swap --to live` moves the fetched shells into the build and stores the build's own copies in
`<dist>-build-shells` — outside `dist-web`, so neither version ships them; `swap --to build` puts them
back for the temp dir's cleanup. The two uploads then differ by the shells and nothing else.

**When a pair is not needed.** When no `/market/s/*` file this build owns is missing from the live
release list — a rebuild of the same commit, a change that renames no chunk — a files version would
add no file, so `check` answers `files-version no`, one version is uploaded and `--promote` is one
deploy, as before. A version uploaded before this change simply has no pair recorded and promotes the
same way.

**`market/release-chunks.json` of the files version.** The files version ships the build's manifest
byte-identical to the final version's, even though its shells name the release before. That is the
choice that keeps the *next* publish correct when a promote stops half-way:

- the row for main `<sha>` lists files the files version really holds, which is the invariant every
  carry step since 2026-10-14 depends on (a listed file must be answerable by the version that lists
  it);
- the next publish reads the live manifest and carries by the recorded time, not by which shell is
  live, so a release left at the files version is carried on by the next build exactly as a completed
  promote would carry it: `--keep 2` carries the two newest rows whatever their age, so the release
  before this one keeps its chunks even if the site sits on a files version for a day;
- the alternative — a manifest without the new row for the files version — would hide the files that
  are live at that moment, so the next carry would treat this release as never uploaded and drop its
  chunks while visitors' pages still load them.

Because `wait` reads that same live manifest, a row for the release is also the proof the files
version is being served; a promote whose manifest never appears says so as the reason it stopped.

**The wait.** `wait --release <sha>` takes the files main `<sha>` owns that no other listed release
owns, and asks the live site for each:

- 16 requests at a time, every round under a `?cb=` value no earlier round used (the zone cache key
  includes the query string, and `/market/s/*` is `immutable`, so a reused query could answer from
  the cache of a round that already saw the file);
- it ends when all of them answered 200 in three full rounds in a row **and** at least 60 s passed
  since the files version was promoted. One missing file resets the streak to zero;
- 5 minutes without that stops the promote: the files version stays live, the final one is never
  deployed, the script says so and exits non-zero;
- a second `--promote` of the same id continues from there — it re-deploys the files version (a no-op
  when already live) and runs the wait again, measuring the 60 s floor and the 5 min cap from that
  moment. Nothing is remembered between the two runs, so a promote interrupted by a dropped ssh
  connection needs no cleanup.

`POKOIN_WEB_ORIGIN` (with `file://<dir>` as an offline stand-in of the live site, the same seam as
`POKOIN_API_HEALTH_URL=file://`), `POKOIN_WEB_WAIT_MIN_S`, `POKOIN_WEB_WAIT_ROUNDS`,
`POKOIN_WEB_TIMEOUT_S` and `POKOIN_WEB_CONCURRENCY` are those numbers; the script's defaults are the
ones above.

**The log.** `$HOME/pokoin-deploy/web-versions.tsv` keeps its `<UTC>\t<version-id>\t<sha>\t<kind>`
columns. The two versions of one build share the `<sha>` column, and that is how `--promote <final
id>` finds its files version. The kinds are `green`/`override` for the final version and
`files-green`/`files-override` for its files version, `files-none` (id column `-`) for a build that
needed no pair, `promoted-files` / `promoted` for the two steps that happened, and
`promoted-unrecorded` for the rollback path. `--promote <files id>` on its own is refused, printing
the pair's id: a files version serves the old shells on purpose, so promoting it alone would leave the
build's own pages off the site forever. In the `N of M retained versions were uploaded through the
gate` line both kinds count, because both versions went through the gate.

**The gate does not move.** `scripts/require-ci-green.sh` and the live API skew check run once, on the
upload path, before either version is uploaded, and `--promote` re-runs its skew check and self-check
exactly as before. Both versions come from the same `git archive <sha>` build directory and the same
gate result, so there is no path where one is uploaded ungated. `--promote` still does not take the
publish lock, which is what keeps a rollback one fast command; a publish and a promote can overlap as
they did before, and a pair is joined by the `<sha>` column rather than by the lock.

**What it costs.** One more uploaded version per build. The tree is the same size, so the
20,000-files-per-version limit is unaffected, but Cloudflare retains twice as many versions for the
same span of releases, and the promote takes ~1 minute longer.

### When a promote stops half-way

`--promote` exits non-zero and leaves the files version at 100%. Nothing is broken: the site serves
the pages visitors had, with the new release's files under them, and the output names the version
that is live and why the wait stopped. `promoted-files` without a later `promoted` for the same
`<sha>` is the same state in the log:

```bash
grep -P '\t(promoted|promoted-files|promoted-unrecorded)$' "$HOME/pokoin-deploy/web-versions.tsv" | tail
```

Then either

1. **finish it**: `scripts/publish-web.sh --promote <final id>` again. It re-deploys the files version,
   waits again from that moment, and promotes the final one when the wait passes. Read what the wait
   printed first — `the live market/release-chunks.json never listed main <sha>` means the files
   version is not being served at all, so check `scripts/with-cf-env wrangler deployments list --name
   pokoin-web` before repeating it; `N files of the release never answered 200` names the files, and
   those answers were cache-busted, so a miss is real. A stop that repeats with the same files named
   is a carry or build problem, not a propagation one: publish the next commit instead, which carries
   them again.
2. **go back**: `scripts/publish-web.sh --promote <older id>` — one deploy, no wait.

Do not delete the `promoted-files` line, and do not hand-deploy the final version with `wrangler
versions deploy` to "save the minute": that is the one-step promote this change exists to avoid, and
it skips the `promoted` line the next publish's gate count reads. The stopped release's chunks stay
live (the files version serves them) and stay listed in the live manifest, so the next publish carries
them whether or not the final version was ever promoted.

### Client fallback

`market/public/chunk-reload.js` is a classic script in the Solid shell's `<head>`, ahead of
the module entry, so it also runs when the entry chunk 404s. It listens for Vite's
`vite:preloadError` (lazy routes and their dependencies), `error` events from `<script>`,
stylesheet and modulepreload elements under `/market/s/` (prefetch hints are ignored), and
unhandled `import()` rejections. The Solid route boundary (`RouteError` in
`solid/src/App.jsx`) calls `window.__pokoinChunkReload(error)` and shows "Loading the
latest Pokoin…" while a reload is pending. When a chunk fails, the script:

1. refetches the file with `cache: 'reload'`, plus every `/market/s/*` file Resource
   Timing lists for this page with a failed status (`cache: 'reload'`) or no status
   (Safari, some Chrome cache hits: `cache: 'no-cache'`, a 304 for a good chunk), and
   reloads once all of them answer 200. The error names only the chunk `import()` asked
   for; when the cached 404 is one of its static dependencies, refreshing only the named
   file let the 404 survive the reload (seen 2026-10-19 after 6383d726). A `?v=` retry of
   the import would not help: it makes a second module instance and its static imports
   still hit the cached 404;
2. else reloads at once if the live `/market/app` names a different entry chunk (a newer release);
3. else retries every 10 s while the deploy propagates, and reloads after the sixth try.

`sessionStorage['pokoin:chunk-reload-at']` allows one reload a minute. A second failure
right after a reload shows the normal route error and does not loop. Offline pages, and
pages where sessionStorage throws, never reload.

## One origin (2026-10-04)

Every game lives on `pokoin.com/{game path}` with soft navigation; there are **no game
subdomains**. DNS records for `onepiece.pokoin.com`, `riftbound.pokoin.com` and
`dashboard.pokoin.com` were deleted on 2026-10-04 (backup with record ids/targets in
pokoin-scanner `docs/dns-backup-2026-10-04-retired-subdomains.json`). Links, scan
catalogs (`pokoin_url`), robots/sitemap and llms.txt all use `https://pokoin.com/...`.
Old `/{game}/{id}` short links open the card (SPA catch-all, `market/src/shortlink.js`).
Host checks for those names left in code (`game.js`, the recents API,
`workers/*`) are dead paths, not link sources. The vanity redirects `cards.`,
`cardcaveau.`, `cardvault.`, `forum.`, `wallet.`, `sitemap.` (301 → pokoin.com) remain.

---

## Previous temporary host (no longer in the request path)

| Host | DNS / Ingress | Origin |
| --- | --- | --- |
| `pokoin.com` | Proxied CNAME → `daaeb13c-6abe-459d-bf52-0079a41d9c79.cfargotunnel.com` | Pi `cloudflared` ingress → `http://127.0.0.1:18078` |
| `www.pokoin.com` | Same tunnel | Same |
| `dashboard.pokoin.com` | Same tunnel | Same |
| `onepiece.pokoin.com` | Same tunnel | Same |
| `riftbound.pokoin.com` | Same tunnel | Same |

**Process:** `systemd` unit `pokoin-web-origin.service` (user `nes`)
- Command: `node /srv/pokoin/web/app/scripts/pokoin-web-origin.mjs`
- Static root: `/srv/pokoin/web/current` (release `f3aef6a` of `origin/main`)
- Serves:
  - Landing page (`/`)
  - The SPA (`/marketplace*`, `/wallet`, `/auth`, `/cart`, `/orders`, `/messages`, `/scan`, …)
  - Numeric shortlinks without slug (e.g. `/239324`)
  - Bot OG HTML (`/marketplace/{lang}/cards/{id}...`)
  - Homepage rails vector (`GET /api/marketplace-home`)
  - Proxies `/api/*` → `http://127.0.0.1:18079` (api.pokoin.com)
  - Proxies `/card-images/*` → `http://127.0.0.1:18081` (cdn.pokoin.com)

> **Note:** This temporary Pi web host was stopped on `2026-10-04` after cutover to Cloudflare Workers Static Assets (`pokoin-web`).

---

## Live Architecture (Cloudflare Workers Static Assets)

| Project | Preview URL | Version |
| --- | --- | --- |
| `pokoin-web` (Cloudflare Workers Static Assets) | `https://pokoin-web.vitologiuseppe17.workers.dev` | `519de49c-0797-46d1-b3a7-9ec67083e6db` |

**Repo files:**
- `wrangler.pokoin-web.jsonc`
- `workers/pokoin-web-assets.js`
- `scripts/write-cloudflare-web-routing.mjs`

**Build:** `scripts/build-web.sh [out]` → `dist-web/` (or `out`), then `node scripts/write-cloudflare-web-routing.mjs <out>`
- `/` → landing (`index.html` copy of `landing.html`)
- `/market/*` is the Solid app (`solid/dist`; `market/public` is its Vite publicDir): `index.html`
  (copied to `app.html`) is the SPA shell, `/market/s/*` the hashed chunks. There is no React build.
- App routes rewrite to `/market/app.html` via `dist-web/_redirects`
- Hashed `/market/s/*` are immutable
- HTML: `Cache-Control: max-age=0, must-revalidate`; no inline scripts, so the CSP `script-src` carries no hashes
- Local check: `node solid/scripts/preview.mjs --dist-web <out> --port <port>` serves the output with the
  same `_redirects` rules (redirects, rewrites, 404 otherwise)

**Worker execution (`run_worker_first`):**
Only these paths run the Worker script:
- `/api/*`
- `/card-images/*`
- `/__/auth/*`
- `/__/firebase/*`
- `/chain/*`
- `/cardscan/identify`
- `/marketplace/competitive/*` and `/pokemon/competitive/*` (301 to `/competitive/*`)

Ordinary HTML, JS, and CSS **do not** run the Worker script.

### The `window.__CF$cv$params` CSP violation (Cloudflare RUM beacon)

Live pages log `Executing inline script violated following Content-Security-Policy directive: "script-src"` for an
inline `<script>` that sets `window.__CF$cv$params = {…}` and then appends
`https://static.cloudflareinsights.com/beacon.min.js`. That script is not ours: it is the
**Web Analytics / Browser Insights RUM beacon injected by Cloudflare's automatic setup**, and its
token is the zone's, not a file in this repo (nothing here references `cloudflareinsights.com`).

It cannot be fixed from this repository, for two independent reasons:

1. **Injection happens after our response.** Cloudflare rewrites HTML in its own post-response phase, so
   the inline beacon is not present in anything the Worker or the asset returns. Nothing we emit can
   carry its nonce, and there is no hash to pin: the payload is per-request (`d`, `vd`, `t`, `s`).
2. **No Worker sees the document.** `/marketplace`, `/` and every other HTML route are answered by
   Workers Static Assets; `run_worker_first` is limited to the API/asset paths above, so a per-request
   CSP nonce would first require moving all HTML behind the Worker and replacing the static `_headers`
   CSP with a generated one.

`script-src 'self' …` deliberately has no `'unsafe-inline'` (see the CSP line in
`scripts/write-cloudflare-web-routing.mjs` → `headerLines()`); do not add one to silence this console
error. Google Customer Reviews is loaded the same way and breaks on inline scripts
(`market/src/google-reviews.js`).

**Fix it in the Cloudflare dashboard**, in this order of preference:

- **Web Analytics → your site → Manage site → Installation → Automatic setup: off**, then add the
  *manual* beacon to the HTML head as an external script. An external `<script src>` is allowed by
  `script-src 'self'` once `https://static.cloudflareinsights.com` is added to it — no inline script,
  no weakening:
  ```html
  <script defer src="https://static.cloudflareinsights.com/beacon.min.js"
          data-cf-beacon='{"token":"<site token>"}'></script>
  ```
  The token is only in the dashboard; it is not committed here.
- Or leave the automatic beacon off entirely and accept losing RUM: Cloudflare's Free plan does not
  offer a CSP-compatible automatic install.
- **Not** the cause, so do not toggle these looking for it: Bot Fight Mode / Scrape Shield / Email
  Obfuscation. Challenge and Bot Fight scripts are `__cf_chl_*` / `cf-chl` and appear only on a
  challenged response, and Email Obfuscation rewrites `mailto:` links, not script tags.

**Why the domain was not attached:**
The Cloudflare account is over the 100,000 Worker-script daily cap until **2026-10-04 00:00 UTC**. On the preview, static files return `200` and `/api` returns `429`.

**Why a narrow Worker still exists:**
1. The SPA calls same-origin `/api` (see `market/src/extension-auth-bridge.js` `publicApiUrl`).
2. Google sign-in uses `authDomain: pokoin.com`, so `/__/auth/*` must stay on that host.

**Extension zip:** 31 MB, above the Static Assets 25 MiB per-file limit, so it is not in the asset upload. Since 2026-10-05 `/download/extension.zip` and `/download/extention.zip` are static `_redirects` rules (302, no Worker) to the Pi CDN copy `https://cdn.pokoin.com/downloads/pokemon-card-extension-<version>.zip` (Pi `/srv/pokoin/card-images/objects/downloads/`). The URL is `EXTENSION_ZIP` in `scripts/write-cloudflare-web-routing.mjs`. The download Worker `pokoin-extension-download` has had no routes since the Pi cutover. `/aab` is a different Worker, `pokoin-aab-downloads`, and those routes were left in place.

---

## Unchanged Hosts (Not Part of This Migration)

| Host | Current Target | Notes |
| --- | --- | --- |
| `api.pokoin.com` | Cloudflare LB: Pi tunnel → Rust edge `127.0.0.1:18079` (0.9), `nespc` k3s (0.1; migrated from `nezopt` 2026-12-18) | Native Rust since 2026-10-09 ([RUST_RUNTIME.md](RUST_RUNTIME.md)) |
| `api2.pokoin.com` | Same Pi origin as `api.pokoin.com` | Unchanged |
| `cdn.pokoin.com` | Pi → Rust CDN `127.0.0.1:18081` | Native Rust since 2026-10-09 |
| `test.pokoin.com` | Vercel A `76.76.21.21` (project `web`) | Unchanged; manual alias, not a project domain |
| `rpc.pokoin.com` | PokoinPoS RPC (health, bootstrap peers, `eth_chainId`) | Unchanged |
| `explorer.pokoin.com` | Vercel `web` via host rewrite → `/explorer/*` | DNS must be CNAME to `cname.vercel-dns.com` |
| `news.pokoin.com` | Vercel Hobby (target: Oracle `pokoin-a1` + Cloudflare Tunnel) | [NEWS.md](NEWS.md) |
| `app.pokoin.com` | Flutter CardVault (Android/iOS) | DNS-only; not on `web` project |

---

## Rollback Procedure (If Preview Cutover Is Attempted and Fails)

The Vercel project `web` (team `giuseppevitolo17s-projects`) and its environment variables were **not deleted**.

1. Remove any `pokoin-web` custom-domain routes if they were added.
2. Set `pokoin.com` and `www.pokoin.com` CNAMEs back to `00dae56389d2f4d1.vercel-dns-017.com`.

---

## API runtime (2026-10-09)

- Every `api.pokoin.com` route, the edge, the CDN, ct-deals and the backend jobs are native Rust on the Pi (`pokoin-rust-api.service`). The Node API, edge and CDN are stopped and their sources were removed from this repo. [RUST_RUNTIME.md](RUST_RUNTIME.md)
- The `nespc` k3s overflow (migrated from `nezopt` on 2026-12-18) runs the same Rust commit (x86_64) as a Cloudflare Load Balancer origin with weight 0.1. [NEZOPT_OVERFLOW.md](NEZOPT_OVERFLOW.md)
- The same-origin `/api/*` proxy in `scripts/pokoin-web-origin.mjs` (the stopped Pi web host above) still points at `127.0.0.1:18079`, now the Rust edge.

---

## Related Documents

- [LANDING.md](LANDING.md) — Landing pipeline, copy, deploy
- [DEPLOY.md](DEPLOY.md) — Production deploy rules
- [MARKET.md](MARKET.md) — Marketplace pipeline and APIs
- [SEO.md](SEO.md) — Marketplace SEO, sitemaps, crawler policy
- [NEWS.md](NEWS.md) — Hypemeter / news.pokoin.com pipeline
- [GAMES.md](GAMES.md) — Multi-game catalog, Pi API, CDN
