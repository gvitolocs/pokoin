/**
 * The state of the two terminal pages, for looking at them locally. The route asks for this before the page is loaded,
 * and only then is the fixture file read; in a production build the read is gone and nothing answers.
 */

let fixture;

export async function loadToolPreview() {
  if (!import.meta.env?.DEV || typeof window === 'undefined') return;
  const params = new URLSearchParams(window.location.search);
  if (!params.get('connectPreview') && !params.get('basketPreview')) return;
  fixture ||= await import('./tool-preview-fixture.js');
}

export const connectPreview = (search) => (fixture ? fixture.connectPreview(search) : null);
export const basketPreview = (search) => (fixture ? fixture.basketPreview(search) : null);
