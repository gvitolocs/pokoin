/** Keeps the page out of search engines while it is open; returns the undo. */
export function noindexPage() {
  const meta = document.createElement('meta');
  meta.setAttribute('name', 'robots');
  meta.setAttribute('data-pokoin-auth', '1');
  meta.setAttribute('content', 'noindex, nofollow');
  document.head.querySelector('meta[name="robots"][data-pokoin-auth="1"]')?.remove();
  document.head.appendChild(meta);
  return () => meta.remove();
}
