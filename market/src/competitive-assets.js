const COMP_CDN = '/card-images/competitive';

export const FLAG = (cc) => {
  const code = String(cc || '').trim().toLowerCase();
  return code ? `${COMP_CDN}/flags/${code}.svg` : '';
};

export const SPRITE = (name) => {
  const id = String(name || '').trim().toLowerCase();
  return id ? `${COMP_CDN}/sprites/${id}.png` : '';
};

export const FORMAT = (id) => {
  const key = String(id || '').trim();
  return key ? `${COMP_CDN}/formats/${key}.png` : '';
};

export const SET_ICON = (code) => {
  const key = String(code || '').trim().toUpperCase().replace(/[^A-Z0-9_-]/g, '');
  return key ? `${COMP_CDN}/sets/${key}.png` : '';
};

export function scanUrl(set, num) {
  const code = String(set || '').trim().toUpperCase().replace(/[^A-Z0-9-]/g, '');
  const raw = String(num || '').trim();
  if (!code || !raw) {
    return '';
  }
  const n = raw.replace(/^0+/, '') || '0';
  const padded = /^\d+$/.test(n) ? n.padStart(3, '0') : n;
  return `${COMP_CDN}/scans/${code}_${padded}_R_EN.png`;
}
