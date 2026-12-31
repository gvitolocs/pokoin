/** Yellow line under a recommendation: hide empty, artist credit and "More <card>" lines. */
export function visibleRecReason(reason) {
  const text = String(reason || '').trim();
  if (!text || /^art by\b/i.test(text) || /^more\s/i.test(text)) return '';
  return text;
}

/** Grey subtitle beside a shelf's title: keep "More …" subtitles, hide empty and artist credits. */
export function visibleShelfSubtitle(subtitle) {
  const text = String(subtitle || '').trim();
  if (!text || /^art by\b/i.test(text)) return '';
  return text;
}
