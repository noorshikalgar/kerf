/* A small line and word diff, used by everything on this page. */
export const esc = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;');
/* pairs of equal positions in a and b, longest common order */
function common(a, b) {
  let s = 0, ea = a.length, eb = b.length;
  while (s < ea && s < eb && a[s] === b[s]) s++;
  while (ea > s && eb > s && a[ea - 1] === b[eb - 1]) { ea--; eb--; }
  const w = eb - s + 1, t = new Uint16Array((ea - s + 1) * w);
  for (let i = ea - s - 1; i >= 0; i--) for (let j = eb - s - 1; j >= 0; j--) t[i * w + j] = a[s + i] === b[s + j] ? t[(i + 1) * w + j + 1] + 1 : Math.max(t[(i + 1) * w + j], t[i * w + j + 1]);
  const out = [];
  for (let i = 0; i < s; i++) out.push([i, i]);
  for (let i = 0, j = 0; i < ea - s && j < eb - s;) if (a[s + i] === b[s + j]) out.push([s + i++, s + j++]); else if (t[(i + 1) * w + j] >= t[i * w + j + 1]) i++; else j++;
  for (let i = 0; ea + i < a.length; i++) out.push([ea + i, eb + i]);
  return out;
}
/* which characters of two similar lines are different; null when the lines have too little in common */
function words(a, b) {
  const cut = (s) => s.match(/\w+|\s+|[^\w\s]/g) || [], x = cut(a), y = cut(b), hit = common(x, y);
  const same = hit.reduce((n, [i]) => n + (x[i].trim() ? x[i].length : 0), 0);
  if (same < Math.max(a.trim().length, b.trim().length) * .35) return null;
  const mark = (parts, keep) => parts.flatMap((p, i) => Array(p.length).fill(!keep.has(i)));
  return [mark(x, new Set(hit.map((h) => h[0]))), mark(y, new Set(hit.map((h) => h[1])))];
}
/* rows: { k: ' ' | '-' | '+', a, b, text, em } */
export function diff(oldText, newText) {
  const a = oldText ? oldText.split('\n') : [], b = newText ? newText.split('\n') : [], rows = [];
  let i = 0, j = 0;
  for (const [p, q] of [...common(a, b), [a.length, b.length]]) {
    const del = [], add = [];
    while (i < p) del.push({ k: '-', a: i + 1, text: a[i++] });
    while (j < q) add.push({ k: '+', b: j + 1, text: b[j++] });
    del.forEach((d, n) => { const e = add[n] && words(d.text, add[n].text); if (e) [d.em, add[n].em] = e; });
    rows.push(...del, ...add);
    if (i < a.length && j < b.length && p < a.length) rows.push({ k: ' ', a: ++i, b: ++j, text: a[i - 1] });
  }
  return rows;
}
export const count = (rows) => [rows.filter((r) => r.k === '+').length, rows.filter((r) => r.k === '-').length];
/* the text of a row as HTML, with syntax colours and changed words */
export function paint(r, colours = true) {
  const kind = Array(r.text.length).fill('');
  if (colours) for (const [re, c] of [[/-?\b\d[\d.:]*\b/g, 'num'], [/"[^"]*"/g, 'str'], [/"[^"]*"(?=\s*:)/g, 'key'], [/<\/?\w+|(?<=[\w"])>/g, 'tag']]) for (const m of r.text.matchAll(re)) kind.fill(c, m.index, m.index + m[0].length);
  let out = '';
  for (let i = 0; i < r.text.length;) {
    let j = i; while (j < r.text.length && kind[j] === kind[i] && !!r.em?.[j] === !!r.em?.[i]) j++;
    let t = esc(r.text.slice(i, j)); if (kind[i]) t = `<span class="k-${kind[i]}">${t}</span>`; out += r.em?.[i] ? `<em>${t}</em>` : t; i = j;
  }
  return out || ' ';
}
export const CLASS = { ' ': '', '-': 'del', '+': 'add' };
export const line = (r, at) => `<div class="l ${CLASS[r.k]}${at ? ' at' : ''}"><span class="a">${r.a || ''}</span><span class="a">${r.b || ''}</span><span class="s">${r.k}</span><span class="x">${paint(r)}</span></div>`;
