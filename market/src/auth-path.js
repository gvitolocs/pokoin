/**
 * Where a visitor goes after signing in. `?from=` is used only when it is a path on this site: one leading slash, then
 * neither a slash nor a backslash, and no control character (browsers drop those, which would bring a second slash up).
 */
export const AFTER_SIGN_IN = '/marketplace';

export function safeAuthPath(from, fallback = AFTER_SIGN_IN) {
  const path = String(from ?? '');
  if (!/^\/(?![/\\])/.test(path) || /[\u0000-\u001f\u007f\\]/.test(path)) return fallback;
  if (/^\/(?:auth|app\/signin)(?:[/?#]|$)/.test(path)) return fallback;
  return path;
}

const ANSWER_PAGES = ['/app/signin', '/app/connect', '/app/basket'];

/** Pages that fill the window: no header, cookie notice or chat button. */
export function isSignInStagePath(pathname) {
  const path = String(pathname || '').replace(/\/$/, '');
  return path === '/auth' || ANSWER_PAGES.includes(path);
}
