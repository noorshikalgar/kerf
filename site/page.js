import { THEMES } from './themes.js';
import { diff, count, paint, line, esc, CLASS } from './diff.js';
const $ = (q, e = document) => e.querySelector(q), $$ = (q, e = document) => [...e.querySelectorAll(q)];

/* ---- themes: the real colours of the app, for the whole page ---- */
function wear(name, keep) {
  for (const [k, v] of Object.entries(THEMES[name])) document.documentElement.style.setProperty('--' + k, v);
  document.documentElement.style.colorScheme = name.endsWith('Light') ? 'light' : 'dark';
  $$('#themes button').forEach((b) => b.setAttribute('aria-pressed', b.dataset.t === name));
  if (keep) try { localStorage.setItem('kerf-theme', name); } catch {}
}
$('#themes').innerHTML = Object.entries(THEMES).map(([n, t]) => `<button data-t="${n}" style="--bg:${t.abyss};--tx:${t.bone};--edge:${t.line}">${n}<span style="background:${t.del_fg}"></span><span style="background:${t.add_fg}"></span></button>`).join('');
$('#themes').onclick = (e) => { const b = e.target.closest('button'); if (b) wear(b.dataset.t, true); };
let saved; try { saved = localStorage.getItem('kerf-theme'); } catch {}
wear(THEMES[saved] ? saved : 'Amber');

/* ---- the working Kerf. The bakery is made up ---- */
const J = (...l) => l.join('\n');
const HOURS = J('{', '  "monday": "closed",', '  "saturday": "7:00 - 14:00",', '  "sunday": "closed"', '}'), HOURS2 = HOURS.replace('"sunday": "closed"', '"sunday": "8:00 - 12:00"');
const HOME = J('<main>', '  <h1>Fresh bread, every morning</h1>', '  <p>We start at four, so you do not have to.</p>', '  <a href="/menu">See the menu</a>', '</main>');
const HOME2 = HOME.replace('Fresh bread', 'Warm bread').replace('See the menu</a>', 'See the summer menu</a>\n  <p>New: peach tart</p>');
const SETS = {
  branch: { from: 'main', to: 'summer-menu', files: {
    'menu/cakes.json': [J('[', '  { "name": "Birthday cake", "price": 24.00 },', '  { "name": "Apple cake", "price": 16.50 },', '  { "name": "Carrot cake", "price": 17.00 }', ']'), J('[', '  { "name": "Birthday cake", "price": 26.00 },', '  { "name": "Apple cake", "price": 16.50 },', '  { "name": "Carrot cake", "price": 17.00 },', '  { "name": "Lemon cake", "price": 17.50 }', ']')],
    'menu/summer.json': ['', J('[', '  { "name": "Peach tart", "price": 14.00 },', '  { "name": "Cold coffee", "price": 3.80 }', ']')],
    'pages/contact.html': [J('<main>', '  <h1>Find us</h1>', '  <p>12 Mill Lane, next to the old bridge</p>', '  <p>Call us: 555 0142</p>', '</main>'), J('<main>', '  <h1>Find us</h1>', '  <p>12 Mill Lane, next to the old bridge</p>', '  <p>Parking behind the shop</p>', '  <p>Call us: 555 0142</p>', '</main>')],
    'pages/flyer.html': [J('<main>', '  <h1>Winter market</h1>', '  <p>Find us at the old bridge</p>', '</main>'), ''],
    'pages/home.html': [HOME, HOME2],
    'shop/hours.json': [HOURS, HOURS2] } },
  work: { from: 'last commit', to: 'not committed', files: {
    'pages/home.html': [HOME2, HOME2.replace('at four, so you do not have to', 'at four and open at seven')],
    'shop/hours.json': [HOURS2, HOURS2.replace('12:00', '13:00')] } },
};
const COMMITS = [['5736f5b', 'We are open on Sundays', '4d'], ['d2cf17a', 'A warmer home page', '3d'], ['4ebe05f', 'The summer menu', '2d']];
for (const s of Object.values(SETS)) s.list = Object.entries(s.files).map(([path, [a, b]]) => { const rows = diff(a, b), starts = rows.map((r, i) => r.k !== ' ' && (i === 0 || rows[i - 1].k === ' ') ? i : -1).filter((i) => i >= 0); return { path, rows, starts, n: count(rows), st: a ? b ? 'M' : 'D' : 'A', read: false }; });
const app = $('#app'), s = { set: 'branch', sel: 4, at: 0, split: false, focus: false };
const cur = () => SETS[s.set], file = () => cur().list[s.sel];
const STAT = { M: 'modc', A: 'addc', D: 'delc' };
const nums = ([a, d]) => (a ? `<span class="addc">+${a}</span>` : '') + (a && d ? ' ' : '') + (d ? `<span class="delc">-${d}</span>` : '');
function halves(rows, at) {
  const L = [], R = []; let i = 0;
  const half = (r, side) => r ? `<div class="l ${CLASS[r.k]}${r.at ? ' at' : ''}"><span class="a">${r[side]}</span><span class="s">${r.k}</span><span class="x">${paint(r)}</span></div>` : '<div class="l no"></div>';
  while (i < rows.length) {
    if (rows[i].k === ' ') { L.push(half(rows[i], 'a')); R.push(half(rows[i++], 'b')); continue; }
    const here = i === at, d = [], a = [];
    while (rows[i]?.k === '-') d.push({ ...rows[i++], at: here }); while (rows[i]?.k === '+') a.push({ ...rows[i++], at: here });
    for (let n = 0; n < Math.max(d.length, a.length); n++) { L.push(half(d[n], 'a')); R.push(half(a[n], 'b')); }
  }
  return `<div class="split"><div class="col">${L.join('')}</div><div class="col">${R.join('')}</div></div>`;
}
function draw() {
  const c = cur(), f = file(), done = c.list.filter((x) => x.read).length, all = c.list.reduce((t, x) => [t[0] + x.n[0], t[1] + x.n[1]], [0, 0]);
  const keep = $('.files .list', app)?.scrollTop || 0; let dir = '';
  const start = f.starts[s.at]; let stop = start; while (f.rows[stop + 1] && f.rows[stop + 1].k !== ' ') stop++;
  const rows = c.list.map((x, i) => { const [d, n] = x.path.split('/'), head = d !== dir ? `<div class="row dir"><span>${dir = d}/</span></div>` : ''; return head + `<button tabindex="-1" class="row${i === s.sel ? ' sel' : ''}${x.read ? ' read' : ''}" data-f="${i}"><span>[${x.read ? 'x' : ' '}]</span><span class="${STAT[x.st]}">${x.st}</span><span class="n"><b>${n}</b></span><span>${nums(x.n)}</span></button>`; }).join('');
  const key = (k, t, a, cl = '') => `<button tabindex="-1" class="${cl}" data-k="${a || k}"><b>${k}</b>${t}</button>`;
  app.className = s.focus ? 'focus' : '';
  app.innerHTML = `<div class="top"><b>sunny-bakery</b><span class="dim thin">/</span><span>${c.from}</span><span class="acc">→</span><b>${c.to}</b><span class="sp"></span><span class="wide">${c.list.length} files</span><span class="thin">${nums(all)}</span></div>
  <div class="body"><div class="side"><div class="box files"><span class="t"><b>files</b></span><div class="list">${rows}</div><span class="f">${done} of ${c.list.length} read</span></div>
  <div class="box commits"><span class="t"><b>commits</b></span><div class="list"><button tabindex="-1" class="row${s.set === 'work' ? ' sel' : ''}" data-k="U"><span class="n">not committed</span><span>2 files</span></button>${COMMITS.map(([h, m, t]) => `<div class="row"><span class="modc">${h}</span><span class="n">${m}</span><span class="dim">${t}</span></div>`).join('')}</div></div></div>
  <div class="box diff"><span class="t"><b>diff</b></span><div class="head"><span class="${STAT[f.st]}">${f.st}</span><span>${f.path.split('/')[0]}/<b>${f.path.split('/')[1]}</b></span>${nums(f.n)}<span class="sp"></span><button class="thin" tabindex="-1" data-k="x">[${f.read ? 'x' : ' '}] ${f.read ? 'read' : 'mark as read'}</button></div><div class="code">${s.split ? halves(f.rows, start) : `<div class="in">${f.rows.map((r, i) => line(r, i >= start && i <= stop)).join('')}</div>`}</div><span class="f">change ${s.at + 1} of ${f.starts.length}</span></div></div>
  <div class="bar"><span class="mode">${s.focus ? 'FOCUS' : 'REVIEW'}</span>${key('n', 'next')}${key('p', 'back')}${key('x', f.read ? 'unread' : 'read')}${key('s', s.split ? 'one column' : 'split', '', 'thin')}${key('U', s.set === 'work' ? 'branch' : 'not committed')}<span class="sp"></span>${key('F', s.focus ? 'leave focus' : 'focus', '', 'thin')}</div>`;
  const list = $('.files .list', app), sel = $('.row.sel', list); list.scrollTop = keep;
  if (sel) { const top = sel.offsetTop - list.offsetTop; if (top < list.scrollTop + 26) list.scrollTop = Math.max(0, top - 30); else if (top + 34 > list.scrollTop + list.clientHeight) list.scrollTop = top + 40 - list.clientHeight; }
}
const go = (d, last) => { const n = cur().list.length; s.sel = (s.sel + d + n) % n; s.at = last ? file().starts.length - 1 : 0; };
const ACT = {
  n: () => ++s.at >= file().starts.length && go(1), p: () => --s.at < 0 && go(-1, true), ']': () => go(1), '[': () => go(-1), ArrowDown: () => go(1), ArrowUp: () => go(-1),
  x: () => { file().read = !file().read; if (file().read) { const n = cur().list.length; for (let i = 1; i < n; i++) if (!cur().list[(s.sel + i) % n].read) { go(i); break; } } },
  s: () => { s.split = !s.split; }, F: () => { s.focus = !s.focus; }, U: () => { s.set = s.set === 'work' ? 'branch' : 'work'; s.sel = s.at = 0; },
};
app.onkeydown = (e) => {
  if (e.ctrlKey || e.metaKey || e.altKey) return;
  if (e.key === 'Escape') { if (s.focus) { s.focus = false; draw(); } else app.blur(); return e.stopPropagation(); }
  const k = ACT[e.key] ? e.key : { u: 'U', f: 'F', N: 'n', P: 'p', X: 'x', S: 's' }[e.key]; if (k) { ACT[k](); draw(); e.preventDefault(); e.stopPropagation(); }
};
app.onclick = (e) => { const f = e.target.closest('[data-f]'), k = e.target.closest('[data-k]'); if (f) { s.sel = +f.dataset.f; s.at = 0; } else if (k) ACT[k.dataset.k](); else return; draw(); app.focus({ preventScroll: true }); };
draw();

/* ---- read it, it changes, see only the new part ---- */
const V = [HOME, HOME2, HOME2.replace('peach tart', 'peach tart and cold coffee')];
const STEPS = [
  { b: 'Mark it as read', m: '[ ]', t: 'not read yet', d: [V[0], V[1]] },
  { b: 'Let somebody change it', m: '[x]', t: 'read', d: [V[0], V[1]] },
  { b: 'Show from the start', m: '[!]', t: 'changed since you read it', d: [V[1], V[2]] },
];
let step = 0;
function again() {
  const p = STEPS[step], rows = diff(...p.d);
  $('#again').innerHTML = `<div class="box"><span class="t"><b>pages/home.html</b></span><div class="head"><span class="acc">${p.m}</span><span>${p.t}</span><span class="sp"></span>${nums(count(rows))}</div><div class="code"><div class="in">${rows.map((r) => line(r)).join('')}</div></div></div>`;
  $('#step').textContent = p.b;
}
$('#step').onclick = () => { step = (step + 1) % 3; again(); }; again();

/* ---- two texts ---- */
const ta = $('#ta'), tb = $('#tb');
ta.value = 'Dear guests,\n\nwe open at 8:00 every day.\nBread is ready at 9:00.\n\nSee you soon'; tb.value = 'Dear guests,\n\nwe open at 7:00 every day, except Monday.\nBread is ready at 9:00.\nCoffee is always ready.\n\nSee you soon';
function compare() {
  const a = ta.value.replace(/\r/g, ''), b = tb.value.replace(/\r/g, '');
  const big = Math.max(a.split('\n').length, b.split('\n').length) > 1500 || Math.max(a.length, b.length) > 200000;
  const rows = big ? [] : diff(a, b), show = (el, skip, raw) => { $('pre', el.parentNode).innerHTML = (big ? raw.split('\n').map((text) => ({ k: ' ', text })) : rows.filter((r) => r.k !== skip)).map((r) => `<div class="${CLASS[r.k]}">${paint(r, false)}</div>`).join(''); roll(el); };
  show(ta, '+', a); show(tb, '-', b);
  const [p, m] = count(rows);
  $('#sum').innerHTML = big ? 'That is a big one. This page stops here, the app does not.' : p + m ? `${nums([p, m])} ${p + m === 1 ? 'line' : 'lines'}` : a ? 'Both sides are the same.' : 'Type or paste something.';
}
const roll = (el) => { const pre = $('pre', el.parentNode); pre.scrollTop = el.scrollTop; pre.scrollLeft = el.scrollLeft; };
let waiting = 0;
for (const el of [ta, tb]) { el.oninput = () => { waiting ||= requestAnimationFrame(() => { waiting = 0; compare(); }); }; el.onscroll = () => roll(el); } compare();

/* ---- download for this computer ---- */
const ua = navigator.userAgent, os = /Android|iPhone|iPad/.test(ua) ? '' : /Windows/.test(ua) ? 'win' : /Mac/.test(ua) ? 'mac' : /Linux/.test(ua) ? 'linux' : '';
if (os) { const li = $(`[data-os=${os}]`); li.classList.add('mine'); $('#dl').textContent = 'Download for ' + $('b', li).textContent; }

/* ---- the map of changes on the right edge, and n / p for this page ---- */
const map = $('#map'), marks = $$('.pair,[data-mark]'), view = document.createElement('u');
map.append(view, ...marks.map((m, i) => { m.id ||= 'change-' + i; const a = document.createElement('a'); a.href = '#' + m.id; a.title = m.dataset.name; a.setAttribute('aria-label', m.dataset.name); a.innerHTML = $('.del', m) ? '<s></s><s></s>' : '<s></s>'; return a; }));
function place() { const h = document.documentElement.scrollHeight; marks.forEach((m, i) => { const r = m.getBoundingClientRect(), a = map.children[i + 1]; a.style.top = (r.top + scrollY) / h * 100 + '%'; a.style.height = r.height / h * 100 + '%'; }); look(); }
function look() { const h = document.documentElement.scrollHeight; view.style.top = scrollY / h * 100 + '%'; view.style.height = innerHeight / h * 100 + '%'; }
new ResizeObserver(place).observe(document.body); addEventListener('scroll', look, { passive: true }); addEventListener('resize', place);
addEventListener('keydown', (e) => {
  if (e.ctrlKey || e.metaKey || e.altKey || e.target.closest('textarea,input') || (e.key !== 'n' && e.key !== 'p')) return;
  const tops = marks.map((m) => m.getBoundingClientRect().top - 88), i = e.key === 'n' ? tops.findIndex((t) => t > 70) : tops.findLastIndex((t) => t < -4);
  if (i >= 0) scrollBy({ top: tops[i] });
});
