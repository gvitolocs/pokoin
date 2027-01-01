import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vite';
import solid from '@solidjs/vite-plugin';
import { productPageForPath } from '../content/product-pages.mjs';
import { renderProductPage, productPagesSitemap } from '../scripts/build-product-pages.mjs';

const rootDir = path.dirname(fileURLToPath(import.meta.url));
const marketDir = path.resolve(rootDir, '../market');
const homeDir = path.resolve(rootDir, '../home');

/** Root icons the landing serves from home/ (same map as market/vite.config.js). */
const rootIcons = {
  '/favicon.ico': 'favicon.ico',
  '/favicon-32x32.png': 'favicon-32x32.png',
  '/favicon-48x48.png': 'favicon-48x48.png',
  '/favicon-96x96.png': 'favicon-96x96.png',
  '/apple-touch-icon.png': 'apple-touch-icon.png',
  '/pokoin-192.png': 'pokoin-192.png',
  '/pokoin-512.png': 'logo.png',
};

const TYPES = {
  '.png': 'image/png',
  '.webp': 'image/webp',
  '.gif': 'image/gif',
  '.svg': 'image/svg+xml',
  '.ico': 'image/x-icon',
  '.woff2': 'font/woff2',
  '.css': 'text/css',
  '.js': 'text/javascript',
};

/** Dev only: /home/* and root icons come from the landing tree, like production. */
function serveLandingHome() {
  return {
    name: 'pokoin-home-assets',
    configureServer(server) {
      server.middlewares.use((req, res, next) => {
        const pathname = decodeURIComponent(String(req.url || '').split('?')[0]);
        const relative = pathname.startsWith('/home/')
          ? pathname.slice('/home/'.length)
          : rootIcons[pathname] || '';
        if (!relative) return next();
        const file = path.resolve(homeDir, relative);
        if (!file.startsWith(homeDir) || !fs.existsSync(file) || !fs.statSync(file).isFile()) return next();
        res.setHeader('Content-Type', TYPES[path.extname(file)] || 'application/octet-stream');
        fs.createReadStream(file).pipe(res);
      });
    },
  };
}

/** Public marketing pages render complete HTML in dev, as in the static build. */
function serveProductPages() {
  return {
    name: 'pokoin-product-pages',
    configureServer(server) {
      server.middlewares.use((req, res, next) => {
        const url = new URL(req.url || '/', 'http://localhost');
        const pathname = url.pathname;
        if (pathname === '/' || pathname === '/landing.html') {
          res.setHeader('Content-Type', 'text/html; charset=utf-8');
          res.setHeader('Cache-Control', 'no-store');
          // The landing island runs from source in dev (build-web.sh points it at the built entry).
          const landing = fs
            .readFileSync(path.resolve(rootDir, '../index.html'), 'utf8')
            .replace('src="/market/landing-island.js"', 'src="/src/landing/island.jsx"');
          if (req.method === 'HEAD') {
            res.end('');
            return;
          }
          server.transformIndexHtml(pathname, landing).then((html) => res.end(html), next);
          return;
        }
        if (pathname === '/sitemap-product-pages.xml') {
          res.setHeader('Content-Type', 'application/xml; charset=utf-8');
          res.end(productPagesSitemap());
          return;
        }
        const page = productPageForPath(pathname);
        if (!page) {
          if (/^\/(features|alternatives|learn)(?:\/|$)/.test(pathname)) {
            res.statusCode = 404;
            res.end('Page not found');
            return;
          }
          next();
          return;
        }
        if (pathname !== page.path) {
          res.writeHead(301, { Location: page.path + url.search });
          res.end();
          return;
        }
        res.setHeader('Content-Type', 'text/html; charset=utf-8');
        res.setHeader('Cache-Control', 'no-store');
        res.end(req.method === 'HEAD' ? '' : renderProductPage(page));
      });
    },
  };
}

/**
 * Rolldown splits every module shared by the entry and a lazy chunk into its
 * own common chunk, so lazy trays / chat / previews turned the first paint
 * into ~19 module requests. Everything statically reachable from the entry
 * is loaded on the first paint anyway: keep it in one chunk, lazy-only code
 * stays split.
 */
function entryGroup(id, ctx) {
  const seen = new Set();
  const walk = (moduleId) => {
    if (seen.has(moduleId)) return false;
    seen.add(moduleId);
    const info = ctx.getModuleInfo(moduleId);
    if (!info) return false;
    if (info.isEntry) return true;
    return info.importers.some(walk);
  };
  return walk(id) ? 'index' : null;
}

/**
 * The typeahead ranker and its catalog: one chunk, fetched once, only on search
 * intent or the search route. Named explicitly because these modules are pulled
 * in from three places at once (the header engine facade, `search-preload.js`
 * on `/marketplace/search`, and `live-suggest.js` on the scan desk); left to
 * automatic splitting they were emitted into more than one graph and the browser
 * downloaded the 562 kB ranker and the localized-name tables twice.
 *
 * Checked before `entryGroup` so a future accidental static import from the
 * first paint cannot fold the ranker back into `index`.
 * `data/localized-names/*` and `suggest-rank-worker.js` stay out: each is
 * already a lazy unit of its own (per language, per worker).
 */
const SUGGEST_CHUNK = new Set([
  'suggest-rank.js',
  'suggest-catalog.js',
  'suggest-engine.js',
  'suggest-live.js',
  'suggest-pool.js',
  'suggest-resolve.js',
  'search-score.js',
  'localized-names.js',
  'suggest-names.js',
  'suggest-sets.js',
  'suggest-artists.js',
]);

function suggestGroup(id) {
  return SUGGEST_CHUNK.has(String(id).split('?')[0].split('/').pop()) ? 'suggest' : null;
}

/**
 * A group takes along what its modules import. Other pages need these two small tables of the ranker's, and without a chunk
 * of their own they brought the other 600 kB to every visitor, because the card desk's code is warmed on idle.
 */
const SHARED_WITH_SUGGEST = /[\\/](?:set-badge-codes|localized-names-data)\.js$/;

function firstPaintGroup(id, ctx) {
  return suggestGroup(id) || entryGroup(id, ctx);
}

/** The site is Solid only. Shared modules come from market/src, so a React
 * import there (or a dependency that brings react along) fails the build. */
const FORBIDDEN = /^(react|react-dom|react-router|react-router-dom)(\/|$)/;
function forbidReact() {
  return {
    name: 'pokoin-forbid-react',
    enforce: 'pre',
    resolveId(source, importer) {
      if (FORBIDDEN.test(source)) {
        throw new Error(`"${source}" imported from ${importer || '?'}: the site is Solid only.`);
      }
      return null;
    },
  };
}

// No `transformIndexHtml` prefetch for the typeahead engine here: a
// `<link rel=prefetch>` is a download, so a cold `/marketplace` load paid for
// the whole 562 kB ranker before any search, and the later dynamic import asked
// for it again. The ranker is one chunk (`suggestGroup`) and loads on search
// intent instead.
export default defineConfig(({ command }) => ({
  // Shared modules build asset URLs from import.meta.env.BASE_URL (flags, game
  // icons, data/catalog.json): market/public is published under /market/, the
  // chunks under /market/s/.
  base: command === 'build' ? '/market/' : '/',
  publicDir: path.join(marketDir, 'public'),
  plugins: [forbidReact(), solid(), serveLandingHome(), serveProductPages()],
  resolve: {
    alias: { '@market': path.join(marketDir, 'src') },
    dedupe: ['solid-js', '@solidjs/web', '@solidjs/signals'],
  },
  build: {
    target: 'es2022',
    assetsDir: 's',
    sourcemap: process.env.SOLID_SOURCEMAP === '1',
    rolldownOptions: {
      output: { codeSplitting: { groups: [{ name: 'search-shared', test: SHARED_WITH_SUGGEST, priority: 10 }, { name: firstPaintGroup }] } },
    },
  },
  server: {
    host: '0.0.0.0',
    port: Number(process.env.PORT) || 5175,
    fs: { allow: [rootDir, marketDir, homeDir] },
    proxy: {
      '/api': {
        target: process.env.POKOIN_API_PROXY || 'https://api.pokoin.com',
        changeOrigin: true,
      },
      '/chain': { target: 'https://rpc.pokoin.com', changeOrigin: true },
      '/cardscan/identify': {
        target: 'https://cardscan.pokoin.com',
        changeOrigin: true,
        rewrite: () => '/identify',
      },
      '/card-images': {
        target: 'https://cdn.pokoin.com',
        changeOrigin: true,
        rewrite: (pathname) => pathname.replace(/^\/card-images/, ''),
      },
    },
  },
}));
