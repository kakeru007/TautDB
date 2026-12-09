'use strict';

/* =====================================================================
   TautDB — Pratinjau Diagram ERD (tabel + relasi foreign key).
   Memakai helper global dari app.js ($, api, L, esc, fmt, ls, toast, …).
   Satu fungsi markup (erdMarkup) dipakai untuk layar dan untuk export SVG.
   ===================================================================== */

const ERD = {
  HEAD: 28, ROW: 20, PAD: 10, MIN_W: 150, MAX_W: 360, MAX_COLS: 30,
  GAP_X: 90, GAP_Y: 28, COL_MAX_H: 2400,
};
const erd = {
  conn: '', db: '', data: null,
  nodes: new Map(),        // nama → { t, x, y, w, h, rows: [col], extra }
  edges: [],               // relasi yang digambar (induk & anak tampil)
  outside: 0,              // relasi ke DB lain / induk tidak tampil
  view: { x: 40, y: 40, k: 1 },
  sel: '', q: '',
};

let erdCtx = null;
function erdTextW(s, bold) {
  if (!erdCtx) erdCtx = document.createElement('canvas').getContext('2d');
  erdCtx.font = `${bold ? 600 : 400} 12px -apple-system, "Segoe UI", system-ui, sans-serif`;
  return erdCtx.measureText(String(s)).width;
}
const erdClip = (s, n) => (s.length > n ? s.slice(0, n - 1) + '…' : s);
const erdPosKey = () => `erd.pos.${erd.conn}|${erd.db}`;

/* Kolom yang menjadi bagian relasi (anak atau induk) per tabel. */
function erdKeyCols() {
  const k = new Map();
  const add = (t, c) => { if (!k.has(t)) k.set(t, new Set()); k.get(t).add(c); };
  for (const r of erd.data.relations) {
    r.columns.forEach((c) => add(r.table, c));
    if (!r.ref_schema) r.ref_columns.forEach((c) => add(r.ref_table, c));
  }
  return k;
}

/* Bangun node (ukuran + baris yang ditampilkan) dan daftar edge sesuai opsi tampilan. */
function erdBuild() {
  const showViews = $('erd-views').checked, keysOnly = $('erd-keys').checked;
  const keyCols = erdKeyCols();
  const fkCols = new Map();
  for (const r of erd.data.relations) {
    if (!fkCols.has(r.table)) fkCols.set(r.table, new Map());
    r.columns.forEach((c, i) => fkCols.get(r.table).set(c, `${r.ref_schema ? r.ref_schema + '.' : ''}${r.ref_table}.${r.ref_columns[i] || ''}`));
  }
  const prev = erd.nodes;
  erd.nodes = new Map();
  for (const t of erd.data.tables) {
    if (t.is_view && !showViews) continue;
    const keys = keyCols.get(t.name) || new Set();
    const isKey = (c) => c.pk || keys.has(c.name);
    let rows = keysOnly ? t.columns.filter(isKey) : t.columns;
    let extra = t.columns.length - rows.length;
    if (!keysOnly && rows.length > ERD.MAX_COLS) {
      let room = ERD.MAX_COLS - rows.filter(isKey).length;
      rows = rows.filter((c) => isKey(c) || room-- > 0);
      extra = t.columns.length - rows.length;
    }
    const fk = fkCols.get(t.name) || new Map();
    rows = rows.map((c) => ({ ...c, fk: fk.get(c.name) || '' }));
    let w = erdTextW(t.name, true) + 2 * ERD.PAD + (t.is_view ? 44 : 0);
    for (const c of rows) w = Math.max(w, 2 * ERD.PAD + 24 + erdTextW(c.name) + 16 + erdTextW(erdClip(c.col_type, 26)));
    w = Math.min(ERD.MAX_W, Math.max(ERD.MIN_W, Math.ceil(w)));
    const h = ERD.HEAD + Math.max(1, rows.length + (extra ? 1 : 0)) * ERD.ROW + 6;
    const old = prev.get(t.name);
    erd.nodes.set(t.name, { t, rows, extra, w, h, x: old?.x ?? 0, y: old?.y ?? 0 });
  }
  erd.edges = [];
  erd.outside = 0;
  for (const r of erd.data.relations) {
    if (!erd.nodes.has(r.table)) continue;
    if (r.ref_schema || !erd.nodes.has(r.ref_table)) { erd.outside++; continue; }
    erd.edges.push(r);
  }
}

/* Tata letak otomatis: peringkat = jarak terpanjang ke tabel induk (induk di kiri, anak di kanan),
   urutan dalam kolom disusun dengan barycenter; tabel tanpa relasi ditaruh di grid di bawahnya. */
function erdAutoLayout(names) {
  const set = new Set(names);
  const parents = new Map(), children = new Map();
  for (const n of names) { parents.set(n, []); children.set(n, []); }
  for (const r of erd.edges) {
    if (r.table === r.ref_table || !set.has(r.table) || !set.has(r.ref_table)) continue;
    parents.get(r.table).push(r.ref_table);
    children.get(r.ref_table).push(r.table);
  }
  const linked = names.filter((n) => parents.get(n).length || children.get(n).length);
  const lonely = names.filter((n) => !parents.get(n).length && !children.get(n).length);

  const rank = new Map(), onStack = new Set();
  const rankOf = (n) => {
    if (rank.has(n)) return rank.get(n);
    onStack.add(n);
    let r = 0;
    for (const p of parents.get(n)) if (!onStack.has(p)) r = Math.max(r, rankOf(p) + 1);
    onStack.delete(n);
    rank.set(n, r);
    return r;
  };
  linked.forEach(rankOf);
  const cols = [];
  for (const n of [...linked].sort()) (cols[rank.get(n)] ||= []).push(n);
  const order = new Map();
  const reindex = () => cols.forEach((c) => c?.forEach((n, i) => order.set(n, i)));
  reindex();
  const bary = (n, nb) => { const v = nb.get(n).filter((m) => order.has(m)); return v.length ? v.reduce((a, m) => a + order.get(m), 0) / v.length : order.get(n); };
  for (let pass = 0; pass < 4; pass++) {
    const nb = pass % 2 ? children : parents;
    const seq = pass % 2 ? [...cols.keys()].reverse() : [...cols.keys()];
    for (const i of seq) { if (cols[i]) { cols[i].sort((a, b) => bary(a, nb) - bary(b, nb)); reindex(); } }
  }

  let x = 0, maxY = 0;
  for (const col of cols) {
    if (!col) continue;
    let y = 0, colW = 0;
    for (const n of col) {
      const nd = erd.nodes.get(n);
      if (y > 0 && y + nd.h > ERD.COL_MAX_H) { x += colW + ERD.GAP_X / 2; y = 0; colW = 0; }
      nd.x = x; nd.y = y;
      y += nd.h + ERD.GAP_Y;
      colW = Math.max(colW, nd.w);
      maxY = Math.max(maxY, y);
    }
    x += colW + ERD.GAP_X;
  }
  const gridW = Math.max(x - ERD.GAP_X, 1100);
  let gx = 0, gy = linked.length ? maxY + ERD.GAP_Y * 2 : 0, rowH = 0;
  for (const n of [...lonely].sort()) {
    const nd = erd.nodes.get(n);
    if (gx > 0 && gx + nd.w > gridW) { gx = 0; gy += rowH + ERD.GAP_Y; rowH = 0; }
    nd.x = gx; nd.y = gy;
    gx += nd.w + ERD.GAP_X / 2;
    rowH = Math.max(rowH, nd.h);
  }
}

/* Posisi tersimpan dipakai bila ada; tabel baru ditaruh di sebelah kanan susunan yang ada. */
function erdPlace(force) {
  const saved = force ? null : ls.get(erdPosKey(), null);
  const names = [...erd.nodes.keys()];
  if (!saved) { erdAutoLayout(names); return; }
  const fresh = [];
  for (const n of names) {
    const p = saved[n];
    if (p) { const nd = erd.nodes.get(n); nd.x = p[0]; nd.y = p[1]; } else fresh.push(n);
  }
  if (!fresh.length) return;
  let right = 0;
  for (const n of names) if (!fresh.includes(n)) { const nd = erd.nodes.get(n); right = Math.max(right, nd.x + nd.w); }
  erdAutoLayout(fresh);
  for (const n of fresh) erd.nodes.get(n).x += right + ERD.GAP_X;
}

function erdSavePos() {
  const o = {};
  for (const [n, nd] of erd.nodes) o[n] = [Math.round(nd.x), Math.round(nd.y)];
  ls.set(erdPosKey(), o);
}

/* Titik jangkar relasi pada sisi tabel, di baris kolom terkait (atau header bila kolom tidak tampil). */
function erdAnchor(nd, col, side) {
  const i = nd.rows.findIndex((c) => c.name === col);
  const y = nd.y + (i < 0 ? ERD.HEAD / 2 : ERD.HEAD + i * ERD.ROW + ERD.ROW / 2 + 3);
  return { x: side > 0 ? nd.x + nd.w : nd.x, y };
}

function erdEdgePath(r) {
  const a = erd.nodes.get(r.table), b = erd.nodes.get(r.ref_table);
  let sa, sb;
  if (a === b) { sa = 1; sb = 1; }
  else if (a.x > b.x + b.w) { sa = -1; sb = 1; }
  else if (b.x > a.x + a.w) { sa = 1; sb = -1; }
  else { sa = 1; sb = 1; }
  const p1 = erdAnchor(a, r.columns[0], sa), p2 = erdAnchor(b, r.ref_columns[0], sb);
  const d = a === b ? 36 : Math.max(40, Math.abs(p2.x - p1.x) / 2);
  const line = `M${p1.x} ${p1.y}C${p1.x + sa * d} ${p1.y},${p2.x + sb * d} ${p2.y},${p2.x} ${p2.y}`;
  // Ujung induk: "tepat satu" (dua garis tegak). Ujung anak: kaki gagak (banyak), lingkaran bila FK boleh NULL.
  const one = `M${p2.x + sb * 7} ${p2.y - 6}V${p2.y + 6}M${p2.x + sb * 11} ${p2.y - 6}V${p2.y + 6}`;
  const many = `M${p1.x + sa * 12} ${p1.y}L${p1.x} ${p1.y - 6}M${p1.x + sa * 12} ${p1.y}L${p1.x} ${p1.y + 6}`;
  const optional = r.columns.some((c) => a.t.columns.find((x) => x.name === c)?.nullable);
  return { line, marks: one + many, optional, circle: { x: p1.x + sa * 17, y: p1.y } };
}

/* Markup SVG. `pal` = warna (variabel CSS di layar, nilai jadi untuk export). */
function erdMarkup(pal, names = [...erd.nodes.keys()]) {
  return `<g class="erd-edges">${erdEdgesMarkup(pal, new Set(names))}</g><g class="erd-tables">${erdTablesMarkup(pal, names)}</g>`;
}

function erdEdgesMarkup(pal, keep) {
  const out = [];
  erd.edges.forEach((r, i) => {
    if (!keep.has(r.table) || !keep.has(r.ref_table)) return;
    const e = erdEdgePath(r);
    const tip = `${r.table}(${r.columns.join(', ')}) → ${r.ref_table}(${r.ref_columns.join(', ')})${r.on_delete ? ` · ON DELETE ${r.on_delete}` : ''}${r.on_update ? ` · ON UPDATE ${r.on_update}` : ''}`;
    out.push(`<g class="erd-edge" data-e="${i}" data-a="${esc(r.table)}" data-b="${esc(r.ref_table)}"><title>${esc(r.name)}: ${esc(tip)}</title>
      <path d="${e.line}" fill="none" stroke="${pal.edge}" stroke-width="1.4"${e.optional ? ' stroke-dasharray="5 4"' : ''}/>
      <path d="${e.marks}" fill="none" stroke="${pal.edge}" stroke-width="1.4"/>
      ${e.optional ? `<circle cx="${e.circle.x}" cy="${e.circle.y}" r="3.5" fill="${pal.panel}" stroke="${pal.edge}" stroke-width="1.2"/>` : ''}
      <path class="hit" d="${e.line}" fill="none" stroke="transparent" stroke-width="10"/></g>`);
  });
  return out.join('');
}

function erdTablesMarkup(pal, names) {
  const out = [];
  for (const n of names) {
    const nd = erd.nodes.get(n);
    if (!nd) continue;
    const { t, rows, extra, w, h } = nd;
    const parts = [`<g class="erd-table" data-t="${esc(n)}" transform="translate(${nd.x} ${nd.y})">`,
      `<rect width="${w}" height="${h}" rx="7" fill="${pal.panel}" stroke="${t.is_view ? pal.muted : pal.line}" stroke-width="1.2"${t.is_view ? ' stroke-dasharray="4 3"' : ''}/>`,
      `<path d="M0 7a7 7 0 0 1 7-7h${w - 14}a7 7 0 0 1 7 7v${ERD.HEAD - 7}h-${w}z" fill="${t.is_view ? pal.viewHead : pal.head}"/>`,
      `<text x="${ERD.PAD}" y="18" font-size="12" font-weight="600" fill="${pal.text}">${esc(erdClip(n, 40))}</text>`];
    if (t.is_view) parts.push(`<text x="${w - ERD.PAD}" y="18" font-size="10" text-anchor="end" fill="${pal.muted}">VIEW</text>`);
    rows.forEach((c, i) => {
      const y = ERD.HEAD + i * ERD.ROW + 17;
      const badge = c.pk ? ['PK', pal.pk] : c.fk ? ['FK', pal.fk] : null;
      parts.push(`<g><title>${esc(c.name)} ${esc(c.col_type)}${c.nullable ? ' NULL' : ' NOT NULL'}${c.fk ? ` → ${esc(c.fk)}` : ''}</title>`);
      if (badge) parts.push(`<text x="${ERD.PAD}" y="${y}" font-size="9" font-weight="700" fill="${badge[1]}">${badge[0]}</text>`);
      parts.push(`<text x="${ERD.PAD + 24}" y="${y}" font-size="12" fill="${pal.text}"${c.pk ? ' font-weight="600"' : ''}>${esc(erdClip(c.name, 34))}</text>`);
      parts.push(`<text x="${w - ERD.PAD}" y="${y}" font-size="11" text-anchor="end" fill="${pal.muted}">${esc(erdClip(c.col_type, 26))}</text></g>`);
    });
    if (extra) parts.push(`<text x="${ERD.PAD + 24}" y="${ERD.HEAD + rows.length * ERD.ROW + 17}" font-size="11" font-style="italic" fill="${pal.muted}">+${fmt(extra)} ${esc(L('kolom lain', 'more columns'))}</text>`);
    if (!rows.length && !extra) parts.push(`<text x="${ERD.PAD}" y="${ERD.HEAD + 17}" font-size="11" fill="${pal.muted}">—</text>`);
    parts.push('</g>');
    out.push(parts.join(''));
  }
  return out.join('');
}

const ERD_SCREEN_PAL = {
  panel: 'var(--panel)', line: 'var(--line)', head: 'var(--hover)', viewHead: 'var(--info-soft)', text: 'var(--text)',
  muted: 'var(--muted)', pk: 'var(--warn)', fk: 'var(--info)', edge: 'var(--muted)',
};

/* ------------------------------------------------------------- Layar */
function erdApplyView() {
  const v = erd.view;
  const root = $('erd-svg').querySelector('#erd-root');
  if (root) root.setAttribute('transform', `translate(${v.x} ${v.y}) scale(${v.k})`);
  $('erd-zoom-val').textContent = Math.round(v.k * 100) + '%';
}

function erdRender() {
  const svg = $('erd-svg');
  const has = !!(erd.data && erd.nodes.size);
  $('erd-empty').hidden = has;
  if (!erd.data) { svg.innerHTML = ''; $('erd-status').textContent = ''; return; }
  if (!erd.nodes.size) $('erd-empty').textContent = L('Database ini tidak punya tabel.', 'This database has no tables.');
  svg.innerHTML = `<g id="erd-root">${erdMarkup(ERD_SCREEN_PAL)}</g>`;
  erdApplyView();
  erdHighlight();
  const tbl = [...erd.nodes.values()].filter((n) => !n.t.is_view).length;
  $('erd-status').textContent = [
    `${fmt(tbl)} ${L('tabel', 'tables')}`,
    erd.nodes.size > tbl ? `${fmt(erd.nodes.size - tbl)} view` : '',
    `${fmt(erd.edges.length)} ${L('relasi', 'relations')}`,
    erd.outside ? `${fmt(erd.outside)} ${L('relasi ke luar database', 'relations outside this database')}` : '',
  ].filter(Boolean).join(' · ');
}

function erdRenderEdges() {
  const g = $('erd-svg').querySelector('.erd-edges');
  if (g) { g.innerHTML = erdEdgesMarkup(ERD_SCREEN_PAL, new Set(erd.nodes.keys())); erdHighlight(); }
}

/* Sorot tabel terpilih + tetangganya, atau hasil pencarian. */
function erdHighlight() {
  const svg = $('erd-svg');
  const q = erd.q.toLowerCase();
  let focus = null;
  if (erd.sel && erd.nodes.has(erd.sel)) {
    focus = new Set([erd.sel]);
    for (const r of erd.edges) {
      if (r.table === erd.sel) focus.add(r.ref_table);
      if (r.ref_table === erd.sel) focus.add(r.table);
    }
  }
  svg.querySelectorAll('.erd-table').forEach((g) => {
    const n = g.dataset.t;
    const match = q && n.toLowerCase().includes(q);
    g.classList.toggle('sel', n === erd.sel);
    g.classList.toggle('match', !!match);
    g.classList.toggle('dim', focus ? !focus.has(n) : !!q && !match);
  });
  svg.querySelectorAll('.erd-edge').forEach((g) => {
    const on = focus && (g.dataset.a === erd.sel || g.dataset.b === erd.sel);
    g.classList.toggle('hl', !!on);
    g.classList.toggle('dim', (!!focus && !on) || (!focus && !!q));
  });
}

function erdBounds(names = [...erd.nodes.keys()]) {
  let x1 = Infinity, y1 = Infinity, x2 = -Infinity, y2 = -Infinity;
  for (const n of names) {
    const nd = erd.nodes.get(n);
    if (!nd) continue;
    x1 = Math.min(x1, nd.x); y1 = Math.min(y1, nd.y); x2 = Math.max(x2, nd.x + nd.w); y2 = Math.max(y2, nd.y + nd.h);
  }
  return x1 === Infinity ? { x: 0, y: 0, w: 1, h: 1 } : { x: x1, y: y1, w: x2 - x1, h: y2 - y1 };
}

function erdFit(names) {
  const st = $('erd-stage').getBoundingClientRect();
  if (!st.width || !erd.nodes.size) return;
  const b = erdBounds(names);
  const k = Math.max(0.1, Math.min(1.25, (st.width - 60) / b.w, (st.height - 70) / b.h));
  erd.view = { k, x: (st.width - b.w * k) / 2 - b.x * k, y: (st.height - b.h * k) / 2 - b.y * k + 10 };
  erdApplyView();
}

function erdZoom(f, cx, cy) {
  const st = $('erd-stage').getBoundingClientRect();
  const v = erd.view;
  cx ??= st.width / 2; cy ??= st.height / 2;
  const k = Math.max(0.1, Math.min(3, v.k * f));
  v.x = cx - ((cx - v.x) * k) / v.k;
  v.y = cy - ((cy - v.y) * k) / v.k;
  v.k = k;
  erdApplyView();
}

function erdSizeStage() {
  const st = $('erd-stage');
  const top = st.getBoundingClientRect().top;
  if (top > 0) st.style.height = Math.max(360, window.innerHeight - top - 24) + 'px';
}

/* ------------------------------------------------------------- Data */
async function erdLoad({ relayout = false, focus = '' } = {}) {
  const conn = $('erd-conn').value, db = $('erd-db').value;
  erd.conn = conn; erd.db = db; erd.sel = focus;
  if (!conn || !db) { erd.data = null; erd.nodes = new Map(); erdRender(); $('erd-empty').textContent = L('Pilih koneksi dan database untuk melihat diagram.', 'Select a connection and database to view the diagram.'); return; }
  $('erd-empty').hidden = false;
  $('erd-empty').textContent = L('Memuat struktur…', 'Loading schema…');
  $('erd-svg').innerHTML = '';
  const data = await api('erd_schema', { connId: conn, dbName: db });
  if (erd.conn !== conn || erd.db !== db) return;   // pilihan sudah berganti selama memuat
  erd.data = data;
  erd.nodes = new Map();
  erdBuild();
  erdPlace(relayout);
  erdRender();
  if (focus && erd.nodes.has(focus)) {
    const names = [focus, ...erd.edges.filter((r) => r.table === focus || r.ref_table === focus).flatMap((r) => [r.table, r.ref_table])];
    erdFit(names);
  } else erdFit();
}

async function erdEnter() {
  erdSizeStage();
  if (!$('erd-conn').value && conns.length) {
    $('erd-conn').value = ds.conn || conns[0].id;
    syncCombo($('erd-conn'));
    await fillDbSelect($('erd-conn'), $('erd-db'));
    if (ds.db && [...$('erd-db').options].some((o) => o.value === ds.db)) { $('erd-db').value = ds.db; syncCombo($('erd-db')); }
    await erdLoad();
  } else if (erd.data) {
    erdRender();
  } else if (!$('erd-conn').value) {
    $('erd-empty').hidden = false;
  }
}

/* Buka diagram untuk koneksi/database tertentu, opsional langsung menyorot satu tabel. */
async function erdOpen(connId, dbName, focus = '') {
  await go('erd');
  if (connId && [...$('erd-conn').options].some((o) => o.value === connId)) { $('erd-conn').value = connId; syncCombo($('erd-conn')); }
  await fillDbSelect($('erd-conn'), $('erd-db'));
  if (dbName && [...$('erd-db').options].some((o) => o.value === dbName)) { $('erd-db').value = dbName; syncCombo($('erd-db')); }
  await erdLoad({ focus });
}

async function erdOpenInDesigner(table, tab) {
  if ($('ds-conn').value !== erd.conn) { $('ds-conn').value = erd.conn; syncCombo($('ds-conn')); await dsConnChanged(); }
  if (ds.db !== erd.db) await dsSelectDb(erd.db);
  ds.tab = tab;
  await dsOpenTable(table);
}

/* ------------------------------------------------------------- Interaksi */
(() => {
  const stage = $('erd-stage'), svg = $('erd-svg');
  let drag = null, raf = 0;
  const local = (e) => { const r = stage.getBoundingClientRect(); return { x: e.clientX - r.left, y: e.clientY - r.top }; };

  svg.addEventListener('pointerdown', (e) => {
    if (e.button !== 0) return;
    const g = e.target.closest('.erd-table');
    const p = local(e);
    drag = g
      ? { kind: 'table', name: g.dataset.t, g, sx: p.x, sy: p.y, ox: erd.nodes.get(g.dataset.t).x, oy: erd.nodes.get(g.dataset.t).y, moved: false }
      : { kind: 'pan', sx: p.x, sy: p.y, ox: erd.view.x, oy: erd.view.y, moved: false };
    svg.setPointerCapture(e.pointerId);
    stage.classList.toggle('panning', !g);
  });
  svg.addEventListener('pointermove', (e) => {
    if (!drag) return;
    const p = local(e);
    const dx = p.x - drag.sx, dy = p.y - drag.sy;
    if (!drag.moved && Math.abs(dx) + Math.abs(dy) < 3) return;
    drag.moved = true;
    if (drag.kind === 'pan') { erd.view.x = drag.ox + dx; erd.view.y = drag.oy + dy; erdApplyView(); return; }
    const nd = erd.nodes.get(drag.name);
    nd.x = Math.round(drag.ox + dx / erd.view.k);
    nd.y = Math.round(drag.oy + dy / erd.view.k);
    drag.g.setAttribute('transform', `translate(${nd.x} ${nd.y})`);
    if (!raf) raf = requestAnimationFrame(() => { raf = 0; erdRenderEdges(); });
  });
  const end = () => {
    if (!drag) return;
    const d = drag;
    drag = null;
    stage.classList.remove('panning');
    if (d.kind === 'table' && d.moved) { erdRenderEdges(); erdSavePos(); return; }
    if (!d.moved) { erd.sel = d.kind === 'table' && erd.sel !== d.name ? d.name : ''; erdHighlight(); }
  };
  svg.addEventListener('pointerup', end);
  svg.addEventListener('pointercancel', end);

  // Gulir = geser; ⌘/Ctrl + gulir (atau pinch trackpad) = zoom di posisi kursor.
  stage.addEventListener('wheel', (e) => {
    if (!erd.data) return;
    e.preventDefault();
    if (e.ctrlKey || e.metaKey) { const p = local(e); erdZoom(Math.exp(-e.deltaY * 0.01), p.x, p.y); return; }
    erd.view.x -= e.deltaX; erd.view.y -= e.deltaY;
    erdApplyView();
  }, { passive: false });

  stage.addEventListener('keydown', (e) => {
    if (!erd.data || e.target !== stage) return;
    const step = 60, k = e.key;
    if (k === '+' || k === '=') erdZoom(1.2);
    else if (k === '-') erdZoom(1 / 1.2);
    else if (k === '0') erdFit();
    else if (k === 'Escape') { erd.sel = ''; erdHighlight(); }
    else if (k.startsWith('Arrow')) {
      erd.view.x += k === 'ArrowLeft' ? step : k === 'ArrowRight' ? -step : 0;
      erd.view.y += k === 'ArrowUp' ? step : k === 'ArrowDown' ? -step : 0;
      erdApplyView();
    } else return;
    e.preventDefault();
  });

  svg.addEventListener('dblclick', (e) => {
    const g = e.target.closest('.erd-table');
    if (g) safe(erdOpenInDesigner)(g.dataset.t, 'cols');
  });

  svg.addEventListener('contextmenu', (e) => {
    const g = e.target.closest('.erd-table');
    if (!g) return;
    e.preventDefault();
    const t = g.dataset.t;
    openCtxMenu(e.clientX, e.clientY, `${erd.db}.${t}`, [
      { label: L('Sorot Relasi', 'Highlight Relations'), run: () => { erd.sel = t; erdHighlight(); } },
      { label: L('Fokus ke Tabel Ini', 'Focus on This Table'), run: () => { erd.sel = t; erdHighlight(); erdFit([t, ...erd.edges.filter((r) => r.table === t || r.ref_table === t).flatMap((r) => [r.table, r.ref_table])]); } },
      '-',
      { label: L('Buka Struktur', 'Open Structure'), run: () => erdOpenInDesigner(t, 'cols') },
      { label: L('Lihat Data', 'View Data'), run: () => erdOpenInDesigner(t, 'data') },
      { label: L('Buka di SQL Query (SELECT 100)', 'Open in SQL Query (SELECT 100)'), run: () => qOpenWith(erd.conn, erd.db, `SELECT * FROM ${qidFor(t, erd.conn)} LIMIT 100;`) },
      { label: L('Salin Nama Tabel', 'Copy Table Name'), run: () => copyText(t, L(`Disalin: ${t}`, `Copied: ${t}`)) },
    ]);
  });

  $('erd-zoom-in').onclick = () => erdZoom(1.2);
  $('erd-zoom-out').onclick = () => erdZoom(1 / 1.2);
  $('erd-fit').onclick = () => erdFit();
  $('erd-reload').onclick = () => busy($('erd-reload'), () => erdLoad({ focus: erd.sel }));
  $('erd-layout').onclick = () => {
    if (!erd.data) return;
    try { localStorage.removeItem('ads.' + erdPosKey()); } catch { /* abaikan */ }
    erdPlace(true);
    erdRender();
    erdFit();
  };
  const rebuild = () => { if (!erd.data) return; erdBuild(); erdPlace(false); erdRender(); };
  $('erd-views').addEventListener('change', () => { ls.set('erd.views', $('erd-views').checked); rebuild(); });
  $('erd-keys').addEventListener('change', () => { ls.set('erd.keys', $('erd-keys').checked); rebuild(); });
  $('erd-views').checked = ls.get('erd.views', true);
  $('erd-keys').checked = ls.get('erd.keys', false);

  $('erd-q').addEventListener('input', () => { erd.q = $('erd-q').value.trim(); erdHighlight(); });
  $('erd-q').addEventListener('keydown', (e) => {
    if (e.key !== 'Enter') return;
    e.preventDefault();
    const q = erd.q.toLowerCase();
    const hit = q && [...erd.nodes.keys()].find((n) => n.toLowerCase() === q) || [...erd.nodes.keys()].find((n) => q && n.toLowerCase().includes(q));
    if (hit) { erd.sel = hit; erdHighlight(); erdFit([hit, ...erd.edges.filter((r) => r.table === hit || r.ref_table === hit).flatMap((r) => [r.table, r.ref_table])]); }
  });

  $('erd-conn').addEventListener('change', safe(async () => { await fillDbSelect($('erd-conn'), $('erd-db')); await erdLoad(); }));
  $('erd-db').addEventListener('change', safe(() => erdLoad()));
  $('erd-export').onclick = () => busy($('erd-export'), erdExport);
  window.addEventListener('resize', () => { if (currentView === 'erd') erdSizeStage(); });
})();

/* ------------------------------------------------------------- Export SVG */
function erdExportSvg() {
  const cs = getComputedStyle(document.documentElement);
  const v = (n) => cs.getPropertyValue(n).trim();
  const pal = {
    panel: v('--panel'), line: v('--line'), head: v('--hover'), viewHead: v('--info-soft'), text: v('--text'),
    muted: v('--muted'), pk: v('--warn'), fk: v('--info'), edge: v('--muted'),
  };
  const b = erdBounds(), m = 24;
  const w = Math.ceil(b.w + 2 * m), h = Math.ceil(b.h + 2 * m);
  return `<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="${b.x - m} ${b.y - m} ${w} ${h}" font-family="-apple-system, 'Segoe UI', system-ui, sans-serif">
<title>${esc(`ERD ${erd.db}`)}</title>
<rect x="${b.x - m}" y="${b.y - m}" width="${w}" height="${h}" fill="${v('--bg')}"/>
${erdMarkup(pal)}
</svg>
`;
}

async function erdExport() {
  if (!erd.data || !erd.nodes.size) throw L('Muat diagram dulu sebelum export.', 'Load a diagram before exporting.');
  const dir = await api('default_export_dir').catch(() => '');
  const def = joinPath(dir, `erd_${erd.db.replace(/[^\w.-]/g, '_')}_${dumpStamp()}.svg`);
  let path = await nativeFileDialog('save', { title: L('Simpan diagram ERD', 'Save ERD diagram'), defaultPath: def, filters: [{ name: 'SVG', extensions: ['svg'] }] });
  if (!path) {
    if (!(await dialog({ title: L('Simpan diagram ERD', 'Save ERD diagram'), body: trPathField('erd-path', def), yes: tt('common.save', null, 'Simpan') }))) return;
    path = $('erd-path').value.trim();
    if (!path) throw L('Path file wajib diisi.', 'File path is required.');
  }
  if (!/\.svg$/i.test(path)) path += '.svg';
  const spec = { path, svg: erdExportSvg(), overwrite: false };
  let r;
  try {
    r = await api('erd_export_svg', { spec });
  } catch (e) {
    if (!/sudah ada/.test(String(e))) throw e;
    if (!(await dialog({ title: L('Timpa file?', 'Overwrite file?'), body: `<p>${esc(String(e))} ${esc(L('Timpa file tersebut?', 'Overwrite that file?'))}</p>`, yes: L('Timpa', 'Overwrite'), danger: true }))) return;
    r = await api('erd_export_svg', { spec: { ...spec, overwrite: true } });
  }
  toast(L(`Diagram disimpan ke ${r.path} (${bytes(r.bytes)}).`, `Diagram saved to ${r.path} (${bytes(r.bytes)}).`), 'ok');
}
