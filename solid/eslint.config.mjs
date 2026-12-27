// `no-undef` over the JavaScript that ships: scripts/js-undef-check.sh, job `js-undef` of
// .github/workflows/js-ci.yml, docs/CI.md ("JavaScript tests"). A name used without being defined throws the first
// time that line runs, which is why this gate has exactly one rule: every other rule is a style argument.
//
// `no-undef` does not read a JSX element name, so it cannot see a component rendered without an import;
// solid/src/lib/jsx-imports.test.js is the check that does.
import globals from 'globals';

// Relative, and relative to the *working directory*: with `-c`, ESLint 9 resolves a `files` pattern against where the
// run was started, not against this file, so an absolute pattern here matches nothing. scripts/js-undef-check.sh cds
// to the repository root, and the root is the frame these paths are written in.
//
// Keep these paths in step with `folders` in that script, which passes the tracked files of those folders by name. A
// file the script names and this config does not match is a warning, and the script's --max-warnings 0 is the failure.
const files = [
  'solid/src/**/*.js',
  'solid/src/**/*.jsx',
  'market/src/**/*.js',
  'market/src/**/*.jsx',
  'workers/**/*.js',
];

// Solid pages and components run in the browser; market/src is shared with the Node build and test scripts. ES
// built-ins (`Object`, `Intl`, `Promise`, `globalThis`) come from ecmaVersion, not from this list.
const runtime = { ...globals.browser, ...globals.node };

export default [
  {
    files,
    languageOptions: {
      ecmaVersion: 'latest',
      sourceType: 'module',
      parserOptions: { ecmaFeatures: { jsx: true } },
      globals: runtime,
    },
    rules: { 'no-undef': 'error' },
  },
  {
    // workers/ are Cloudflare Workers module handlers: the Cache API and worker-scope names (`self`, `caches`,
    // `clients`) that the browser and Node lists above do not carry, and the two Workers-only constructors they run on.
    files: ['workers/**/*.js'],
    languageOptions: {
      globals: {
        ...runtime,
        ...globals.worker,
        ...globals.serviceworker,
        HTMLRewriter: 'readonly',
        WebSocketPair: 'readonly',
      },
    },
  },
];
