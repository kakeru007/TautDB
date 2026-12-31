'use strict';

/* =====================================================================
   TautDB — frontend
   Semua perintah ke backend lewat api(cmd, args) → command Tauri "call".
   ===================================================================== */

const T = window.__TAURI__;
async function api(cmd, args = {}) {
  try { return await T.core.invoke('call', { cmd, args }); }
  catch (e) {
    if (String(e).startsWith('LOCKED')) showLock();
    throw e;
  }
}
const cancelJob = () => T.core.invoke('cancel_job');
const $ = (id) => document.getElementById(id);
const $$ = (sel, root = document) => [...root.querySelectorAll(sel)];

const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
const isEn = () => (typeof window.isEn === 'function' ? window.isEn() : false);
const K = (s) => (typeof window.adaptPlatformText === 'function' ? window.adaptPlatformText(s) : s);
const L = (id, en) => K(isEn() ? en : id);
const tt = (k, vars, fb) => K(typeof window.t === 'function' ? window.t(k, vars) : fb);
const IS_MAC = window.IS_MAC ?? /Mac|iPhone|iPad|iPod/i.test(navigator.platform || navigator.userAgent || '');
const isMod = (e) => e.metaKey || (!IS_MAC && e.ctrlKey);
const joinPath = (dir, name) => (dir ? dir.replace(/[\/\\]+$/, '') + (dir.includes('\\') ? '\\' : '/') : '') + name;
const fmt = (n) => Number(n || 0).toLocaleString(isEn() ? 'en-US' : 'id-ID');
const bytes = (n) => {
  n = Number(n || 0);
  const u = ['B', 'KB', 'MB', 'GB', 'TB'];
  let i = 0;
  while (n >= 1024 && i < u.length - 1) { n /= 1024; i++; }
  return `${n.toFixed(i ? 1 : 0)} ${u[i]}`;
};
const dur = (ms) => isEn()
  ? (ms < 1000 ? `${ms} ms` : ms < 60000 ? `${(ms / 1000).toFixed(1)} s` : `${Math.floor(ms / 60000)} min ${Math.round((ms % 60000) / 1000)} s`)
  : (ms < 1000 ? `${ms} md` : ms < 60000 ? `${(ms / 1000).toFixed(1)} dtk` : `${Math.floor(ms / 60000)} mnt ${Math.round((ms % 60000) / 1000)} dtk`);
const clone = (o) => JSON.parse(JSON.stringify(o));

const ls = {
  get(k, d = null) { try { const v = localStorage.getItem('ads.' + k); return v == null ? d : JSON.parse(v); } catch { return d; } },
  set(k, v) { try { localStorage.setItem('ads.' + k, JSON.stringify(v)); } catch { /* abaikan */ } },
};

/* ------------------------------------------------------------- Toast */
function toast(msg, kind = '') {
  const el = document.createElement('div');
  el.className = 'toast ' + kind;
  el.innerHTML = `<span>${esc(msg)}</span><button class="x" title="${esc(tt('common.close', null, 'Tutup'))}">✕</button>`;
  $('toasts').appendChild(el);
  const close = () => el.remove();
  el.querySelector('.x').onclick = close;
  setTimeout(close, kind === 'err' ? 10000 : 4000);
}
const fail = (e) => { if (!String(e).startsWith('LOCKED')) toast(String(e), 'err'); };

/* Jalankan aksi tombol dengan indikator sibuk & penanganan error. */
async function busy(btn, fn) {
  if (btn?.disabled) return;
  if (btn) { btn.disabled = true; btn.classList.add('busy'); }
  try { return await fn(); }
  catch (e) { fail(e); }
  finally { if (btn) { btn.disabled = false; btn.classList.remove('busy'); } }
}
const safe = (fn) => (...a) => Promise.resolve().then(() => fn(...a)).catch(fail);

/* ------------------------------------------------------------- Dialog */
let dialogResolve = null;
function dialog({ title, body = '', yes = null, no = null, danger = false, ack = null, typeWord = null, wide = false, hideNo = false, onOpen = null }) {
  yes = yes ?? tt('common.continue', null, 'Lanjutkan');
  no = no ?? tt('common.cancel', null, 'Batal');
  return new Promise((resolve) => {
    $('dialog-title').textContent = title;
    $('dialog-body').innerHTML = body;
    $('dialog-box').classList.toggle('wide', wide);
    const y = $('dialog-yes'), n = $('dialog-no');
    y.textContent = yes;
    n.textContent = no;
    n.hidden = hideNo;
    y.className = 'btn ' + (danger ? 'danger' : 'primary');
    $('dialog-confirm-wrap').hidden = !ack && !typeWord;
    $('dialog-ack-wrap').hidden = !ack;
    $('dialog-type-wrap').hidden = !typeWord;
    $('dialog-ack').checked = false;
    $('dialog-ack-text').textContent = ack || '';
    $('dialog-type-word').textContent = typeWord || '';
    $('dialog-type').value = '';
    const update = () => { y.disabled = (ack && !$('dialog-ack').checked) || (typeWord && $('dialog-type').value !== typeWord); };
    $('dialog-ack').onchange = update;
    $('dialog-type').oninput = update;
    update();
    $('dialog').hidden = false;
    dialogResolve = (v) => { $('dialog').hidden = true; dialogResolve = null; resolve(v); };
    y.onclick = () => dialogResolve(true);
    n.onclick = () => dialogResolve(false);
    $$('#dialog-body input').forEach((inp) => inp.addEventListener('keydown', (e) => { if (e.key === 'Enter' && !y.disabled) { e.preventDefault(); y.click(); } }));
    if (onOpen) onOpen();
    setTimeout(() => (typeWord ? $('dialog-type') : $('dialog-body').querySelector('input') || y).focus(), 30);
  });
}
$('dialog-type').addEventListener('keydown', (e) => { if (e.key === 'Enter' && !$('dialog-yes').disabled) $('dialog-yes').click(); });

/* ------------------------------------------------------------- Combo: <select> yang bisa dicari */
function enhanceCombo(sel, opts = {}) {
  if (sel._combo) return;
  const wrap = document.createElement('span');
  wrap.className = 'combo-wrap';
  // Dropdown di dalam baris/chip: lebar tetap, sejajar dengan elemen lain.
  if (opts.width) {
    wrap.classList.add('inline');
    wrap.style.width = `${opts.width}px`;
  }
  sel.parentNode.insertBefore(wrap, sel);
  wrap.appendChild(sel);
  const input = document.createElement('input');
  input.className = 'combo-input';
  input.autocomplete = 'off';
  input.spellcheck = false;
  wrap.appendChild(input);
  const list = document.createElement('div');
  list.className = 'combo-list';
  list.hidden = true;
  wrap.appendChild(list);
  let hl = -1, items = [];
  // Mode fixed: daftar dipasang relatif ke layar agar tidak terpotong oleh `overflow` tabel/kartu; dibuka ke atas bila bawahnya sempit.
  const place = () => {
    if (!opts.fixed || list.hidden) return;
    if (!input.isConnected) { stopTracking(); return; }
    const r = input.getBoundingClientRect();
    const below = window.innerHeight - r.bottom - 10, above = r.top - 10;
    const up = below < 160 && above > below;
    list.style.left = `${Math.max(4, Math.min(r.left, window.innerWidth - 240))}px`;
    list.style.minWidth = `${Math.max(r.width, 200)}px`;
    list.style.maxHeight = `${Math.max(100, Math.min(280, up ? above : below))}px`;
    list.style.top = up ? 'auto' : `${r.bottom + 3}px`;
    list.style.bottom = up ? `${window.innerHeight - r.top + 3}px` : 'auto';
  };
  const startTracking = () => { window.addEventListener('scroll', place, true); window.addEventListener('resize', place); };
  function stopTracking() { window.removeEventListener('scroll', place, true); window.removeEventListener('resize', place); }
  if (opts.fixed) list.classList.add('fixed');

  const tStr = (k, vars, fb) => (typeof window.t === 'function' ? window.t(k, vars) : fb);
  const isConn = sel.classList.contains('conn-select');
  const colorClasses = ['c-red', 'c-orange', 'c-amber', 'c-green', 'c-blue', 'c-purple', 'c-slate'];
  const activeDot = isConn ? document.createElement('span') : null;
  if (activeDot) {
    activeDot.className = 'combo-active-dot';
    activeDot.hidden = true;
    wrap.insertBefore(activeDot, input);
  }
  const expandedGroups = new Set();
  let visibleItems = [];
  const placeholder = () => [...sel.options].find((o) => o.value === '')?.text || tStr('common.choose', null, 'Pilih…');
  const sync = () => {
    const o = sel.selectedOptions[0];
    input.value = o && o.value !== '' ? o.text : '';
    input.placeholder = placeholder();
    input.disabled = sel.disabled || sel.options.length === 0 || (sel.options.length === 1 && sel.options[0].value === '');
    if (isConn && activeDot) {
      activeDot.classList.remove(...colorClasses);
      const col = o && o.value !== '' ? (o.dataset.color || '') : '';
      if (col) {
        activeDot.classList.add('c-' + col);
        activeDot.hidden = false;
        input.classList.add('has-conn-dot');
      } else {
        activeDot.hidden = true;
        input.classList.remove('has-conn-dot');
      }
    }
  };
  const render = (all) => {
    const qv = all ? '' : input.value.toLowerCase().trim();
    items = [...sel.options].filter((o) => {
      if (o.value === '') return false;
      if (!qv) return true;
      const grp = o.parentElement?.tagName === 'OPTGROUP' ? (o.parentElement.label || '') : '';
      return o.text.toLowerCase().includes(qv) || grp.toLowerCase().includes(qv);
    });
    const shown = items.slice(0, 400);
    if (!shown.length) {
      visibleItems = [];
      list.innerHTML = `<div class="combo-empty">${esc(tStr('common.no_match', null, 'Tidak ada yang cocok'))}</div>`;
      return;
    }

    if (isConn && shown.some((o) => o.parentElement?.tagName === 'OPTGROUP')) {
      const grpMap = new Map();
      for (const o of shown) {
        const pg = o.parentElement?.tagName === 'OPTGROUP' ? o.parentElement : null;
        const gLabel = pg ? (pg.label || '') : '';
        const gColor = pg?.dataset?.color || '';
        if (!grpMap.has(gLabel)) grpMap.set(gLabel, { color: gColor, opts: [] });
        grpMap.get(gLabel).opts.push(o);
      }
      visibleItems = [];
      const rows = [];
      for (const [gLabel, gData] of grpMap.entries()) {
        const isOpen = qv !== '' || expandedGroups.has(gLabel);
        if (gLabel) {
          const gCls = gData.color ? 'c-' + gData.color : '';
          rows.push(`<div class="combo-grp combo-grp-toggle ${gCls}" data-cgrp="${esc(gLabel)}">
            <span class="grp-title">${isOpen ? '▾' : '▸'}${gData.color ? '<span class="grp-color-dot"></span>' : ''}${esc(gLabel)}</span>
            <span class="cnt">${gData.opts.length}</span>
          </div>`);
        }
        if (isOpen || !gLabel) {
          for (const o of gData.opts) {
            const idx = visibleItems.length;
            visibleItems.push(o);
            const colCls = o.dataset.color ? 'c-' + o.dataset.color : '';
            rows.push(`<div class="combo-item conn-opt ${colCls} ${o.value === sel.value ? 'sel' : ''} ${idx === hl ? 'hl' : ''}" data-i="${idx}" title="${esc(o.text)}"><span class="combo-dot"></span><span style="overflow:hidden;text-overflow:ellipsis">${esc(o.text)}</span></div>`);
          }
        }
      }
      list.innerHTML = rows.join('');
      return;
    }

    visibleItems = shown;
    let lastGrp = null;
    const rows = [];
    shown.forEach((o, i) => {
      const grp = o.parentElement?.tagName === 'OPTGROUP' ? (o.parentElement.label || '') : '';
      if (grp && grp !== lastGrp) {
        lastGrp = grp;
        rows.push(`<div class="combo-grp">${esc(grp)}</div>`);
      } else if (!grp && lastGrp !== null) {
        lastGrp = '';
      }
      if (isConn) {
        const colCls = o.dataset.color ? 'c-' + o.dataset.color : '';
        rows.push(`<div class="combo-item conn-opt ${colCls} ${o.value === sel.value ? 'sel' : ''} ${i === hl ? 'hl' : ''}" data-i="${i}" title="${esc(o.text)}"><span class="combo-dot"></span><span style="overflow:hidden;text-overflow:ellipsis">${esc(o.text)}</span></div>`);
      } else {
        rows.push(`<div class="combo-item ${o.value === sel.value ? 'sel' : ''} ${i === hl ? 'hl' : ''}" data-i="${i}" title="${esc(o.text)}">${esc(o.text)}</div>`);
      }
    });
    if (items.length > 400) {
      rows.push(`<div class="combo-empty">${esc(tStr('common.more_narrow', { n: fmt(items.length - 400) }, `…${fmt(items.length - 400)} lagi — ketik untuk mempersempit`))}</div>`);
    }
    list.innerHTML = rows.join('');
  };
  const open = (all) => { hl = -1; if (all) expandedGroups.clear(); render(all); list.hidden = false; if (opts.fixed) { place(); startTracking(); } };
  const close = () => { list.hidden = true; stopTracking(); sync(); };
  const pick = (o) => {
    if (!o) return;
    const changed = sel.value !== o.value;
    sel.value = o.value;
    close();
    if (changed) sel.dispatchEvent(new Event('change', { bubbles: true }));
  };
  input.addEventListener('focus', () => { input.select(); open(true); });
  input.addEventListener('input', () => { hl = 0; render(false); list.hidden = false; place(); });
  input.addEventListener('blur', () => setTimeout(close, 150));
  input.addEventListener('keydown', (e) => {
    if (e.key === 'ArrowDown') {
      hl = Math.min(hl + 1, Math.max(0, visibleItems.length - 1));
      render(input.value === '');
      list.querySelectorAll('.combo-item')[hl]?.scrollIntoView({ block: 'nearest' });
      e.preventDefault();
    } else if (e.key === 'ArrowUp') {
      hl = Math.max(hl - 1, 0);
      render(input.value === '');
      list.querySelectorAll('.combo-item')[hl]?.scrollIntoView({ block: 'nearest' });
      e.preventDefault();
    } else if (e.key === 'Enter') { pick(visibleItems[Math.max(hl, 0)]); input.blur(); e.preventDefault(); }
    else if (e.key === 'Escape') { close(); input.blur(); e.stopPropagation(); }
  });
  list.addEventListener('mousedown', (e) => {
    const gt = e.target.closest('.combo-grp-toggle');
    if (gt) {
      e.preventDefault();
      const g = gt.dataset.cgrp;
      if (expandedGroups.has(g)) expandedGroups.delete(g); else expandedGroups.add(g);
      hl = -1;
      render(true);
      return;
    }
    const it = e.target.closest('.combo-item');
    if (it) { e.preventDefault(); pick(visibleItems[Number(it.dataset.i)]); input.blur(); }
  });
  new MutationObserver(sync).observe(sel, { childList: true, attributes: true });
  sel.addEventListener('change', sync);
  sel._combo = { sync };
  sync();
}
const syncCombo = (sel) => sel._combo?.sync();

/** Dropdown nama kolom/tabel yang dirender ulang (editor pemetaan, Designer): pasang pencarian di tiap render. */
function enhanceNames(root, selector, width) {
  if (!root) return;
  $$(selector, root).forEach((s) => enhanceCombo(s, { fixed: true, width }));
}

/* Isi <select> lalu pulihkan pilihan terakhir (diingat per id elemen). */
function setOptions(sel, html, preferred) {
  sel.innerHTML = html;
  const remembered = ls.get('sel.' + sel.id);
  for (const v of [preferred, remembered]) {
    if (v && [...sel.options].some((o) => o.value === v)) { sel.value = v; break; }
  }
  syncCombo(sel);
}
document.addEventListener('change', (e) => {
  if (e.target.tagName === 'SELECT' && e.target.id && e.target.classList.contains('combo')) ls.set('sel.' + e.target.id, e.target.value);
});

/* ------------------------------------------------------------- Checklist */
function checklist(el, items, { placeholder = null, emptyText = null, selected = [] } = {}) {
  const customPh = placeholder, customEmpty = emptyText;
  const state = new Set(selected.filter((v) => items.some((i) => i.value === v)));
  el.innerHTML = `
    <div class="cl-head">
      <input placeholder="${esc(customPh ?? L('Cari…', 'Search…'))}">
      <button class="btn small" data-a="all">${esc(L('Pilih semua yang tampil', 'Select all visible'))}</button>
      <button class="btn small ghost" data-a="none">${esc(L('Hapus pilihan', 'Clear selection'))}</button>
      <span class="cl-count"></span>
    </div>
    <div class="cl-body"></div>`;
  const input = el.querySelector('input'), body = el.querySelector('.cl-body'), count = el.querySelector('.cl-count');
  const allBtn = el.querySelector('[data-a=all]'), noneBtn = el.querySelector('[data-a=none]');
  const visible = () => {
    const qv = input.value.toLowerCase().trim();
    return items.filter((it) => !qv || it.label.toLowerCase().includes(qv));
  };
  const render = () => {
    input.placeholder = customPh ?? L('Cari…', 'Search…');
    allBtn.textContent = L('Pilih semua yang tampil', 'Select all visible');
    noneBtn.textContent = L('Hapus pilihan', 'Clear selection');
    const vis = visible();
    const emp = customEmpty ?? L('Tidak ada data.', 'No data.');
    body.innerHTML = vis.length
      ? vis.map((it) => `<label class="check cl-item" title="${esc(it.label)}"><input type="checkbox" value="${esc(it.value)}" ${state.has(it.value) ? 'checked' : ''}> ${esc(it.label)}${it.hint ? `<span class="hint">${esc(it.hint)}</span>` : ''}</label>`).join('')
      : `<div class="muted small pad">${esc(emp)}</div>`;
    count.textContent = state.size
      ? L(`${fmt(state.size)} dari ${fmt(items.length)} dipilih`, `${fmt(state.size)} of ${fmt(items.length)} selected`)
      : L(`${fmt(items.length)} item · belum ada yang dipilih (= semua)`, `${fmt(items.length)} items · none selected (= all)`);
  };
  input.addEventListener('input', render);
  body.addEventListener('change', (e) => { e.target.checked ? state.add(e.target.value) : state.delete(e.target.value); render(); });
  allBtn.onclick = () => { visible().forEach((it) => state.add(it.value)); render(); };
  noneBtn.onclick = () => { state.clear(); render(); };
  render();
  el._cl = { values: () => items.map((i) => i.value).filter((v) => state.has(v)), refresh: render };
  return el._cl;
}

/* ------------------------------------------------------------- Navigasi */
let currentView = 'home';
// Urutan = pintasan ⌘1…⌘9; view sesudah indeks 9 tidak punya pintasan angka.
const VIEWS = ['home', 'conn', 'designer', 'query', 'audit', 'clone', 'transfer', 'reports', 'help', 'settings', 'merge', 'dump', 'maps', 'pipeline', 'find', 'tabular', 'diff', 'monitor', 'erd', 'multi'];

async function go(view) {
  if (view === currentView) return;
  if (currentView === 'designer' && !(await dsConfirmDiscard())) return;
  if (view !== 'monitor') monStopTimer();
  currentView = view;
  $$('.nav[data-view]').forEach((x) => x.classList.toggle('active', x.dataset.view === view));
  $$('.nav-group').forEach((g) => g.querySelector('.nav-parent').classList.toggle('active', !!g.querySelector('.nav-menu .nav.active')));
  navMenuClose();
  $$('.view').forEach((v) => v.classList.toggle('active', v.id === 'view-' + view));
  $('main').scrollTop = 0;
  ls.set('view', view);
  if (view === 'home') renderHome().catch(fail);
  if (view === 'reports') loadReports().catch(fail);
  if (view === 'maps') loadMaps().catch(fail);
  if (view === 'pipeline') loadPipelines().catch(fail);
  if (view === 'multi') dtEnter().catch(fail);
  if (view === 'find') findEnter().catch(fail);
  if (view === 'tabular') tabularEnter().catch(fail);
  if (view === 'diff') diffEnter().catch(fail);
  if (view === 'monitor') monEnter().catch(fail);
  if (view === 'erd') erdEnter().catch(fail);
  if (view === 'designer') dsEnter().catch(fail);
  if (view === 'query') qEnter().catch(fail);
  if (view === 'transfer') { trSyncSideLabels(); trLoadSavedList().catch(fail); }
  if (view === 'settings') renderSettings().catch(fail);
}

function gotoHelp(section) {
  go('help').then(() => {
    const el = document.querySelector(`#help-body section[data-help="${section}"]`);
    if (el) { el.scrollIntoView({ behavior: 'smooth', block: 'start' }); el.classList.remove('flash'); void el.offsetWidth; el.classList.add('flash'); }
  });
}

$$('.nav[data-view]').forEach((b) => b.addEventListener('click', () => { navMenuClose(); go(b.dataset.view); }));

/* Submenu navigasi: klik untuk buka/tutup, ↑/↓ pindah item, Esc atau klik di luar untuk menutup. */
function navMenuClose(focusParent = false) {
  $$('.nav-group').forEach((g) => {
    const p = g.querySelector('.nav-parent');
    if (p.getAttribute('aria-expanded') !== 'true') return;
    p.setAttribute('aria-expanded', 'false');
    g.querySelector('.nav-menu').hidden = true;
    if (focusParent) p.focus();
  });
}
$$('.nav-group').forEach((g) => {
  const parent = g.querySelector('.nav-parent');
  const menu = g.querySelector('.nav-menu');
  const items = () => [...menu.querySelectorAll('.nav')];
  const open = (focus) => {
    navMenuClose();
    parent.setAttribute('aria-expanded', 'true');
    menu.hidden = false;
    if (focus) (menu.querySelector('.nav.active') || items()[0]).focus();
  };
  parent.addEventListener('click', () => (menu.hidden ? open(false) : navMenuClose()));
  parent.addEventListener('keydown', (e) => {
    if (e.key === 'ArrowDown' || e.key === 'Enter' || e.key === ' ') { e.preventDefault(); open(true); }
  });
  menu.addEventListener('keydown', (e) => {
    const list = items();
    const i = list.indexOf(document.activeElement);
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      list[(i + (e.key === 'ArrowDown' ? 1 : -1) + list.length) % list.length].focus();
    } else if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); navMenuClose(true); }
    else if (e.key === 'Tab') navMenuClose();
  });
});
document.addEventListener('click', (e) => { if (!e.target.closest('.nav-group')) navMenuClose(); });

/* Tombol ☰ / ⌘B: sembunyikan/tampilkan explorer database (di jendela sempit tampil melayang). */
const explorerNarrow = matchMedia('(max-width: 900px)');
function explorerShown() {
  const app = document.querySelector('.app');
  return explorerNarrow.matches ? app.classList.contains('explorer-open') : !app.classList.contains('no-explorer');
}
/* Samakan status tombol dengan explorer: ikon panel terisi = explorer tampil. */
function explorerSync() {
  const on = explorerShown();
  const b = $('explorer-toggle');
  b.setAttribute('aria-pressed', String(on));
  b.title = K((on ? L('Sembunyikan', 'Hide') : L('Tampilkan', 'Show')) + ' explorer database (⌘B)');
}
function explorerToggle() {
  const app = document.querySelector('.app');
  if (explorerNarrow.matches) app.classList.toggle('explorer-open');
  else {
    app.classList.toggle('no-explorer');
    ls.set('explorer.hidden', app.classList.contains('no-explorer'));
  }
  explorerSync();
}
if (ls.get('explorer.hidden', false)) document.querySelector('.app').classList.add('no-explorer');
$('explorer-toggle').addEventListener('click', explorerToggle);
explorerNarrow.addEventListener('change', explorerSync);
explorerSync();
document.addEventListener('click', (e) => {
  const h = e.target.closest('[data-goto-help]');
  if (h) { e.preventDefault(); gotoHelp(h.dataset.gotoHelp); return; }
  const v = e.target.closest('[data-view-link]');
  if (v) { e.preventDefault(); go(v.dataset.viewLink); }
});

document.addEventListener('keydown', (e) => {
  if (e.key === 'Escape') {
    if ($('cmdk') && !$('cmdk').hidden) { cmdkClose(); return; }
    if ($('ctx-menu') && !$('ctx-menu').hidden) { closeCtxMenu(); return; }
    if (dialogResolve) { dialogResolve(false); return; }
    if ($('val-drawer') && !$('val-drawer').hidden) { closeValueInspector(); return; }
  }
  if ((e.metaKey || e.ctrlKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === 'k') {
    if (!$('lock').hidden) return;
    e.preventDefault();
    cmdkOpen();
    return;
  }
  if (!isMod(e)) return;
  if (!$('lock').hidden) { e.preventDefault(); return; }
  if (((e.metaKey && e.ctrlKey) || (!IS_MAC && e.ctrlKey && e.altKey)) && e.key.toLowerCase() === 'l') { e.preventDefault(); lockNow(); return; }
  if (e.key === ',') { e.preventDefault(); go('settings'); return; }
  if (e.key.toLowerCase() === 'b' && !e.shiftKey && !e.altKey) { e.preventDefault(); explorerToggle(); return; }
  if (e.key.toLowerCase() === 'd' && e.shiftKey && !e.altKey && ds.db) { e.preventDefault(); dsDbSwitch(); return; }
  if (/^[1-9]$/.test(e.key)) { e.preventDefault(); go(VIEWS[Number(e.key) - 1]); }
  else if (e.key === 'Enter' && currentView === 'designer' && ds.obj?.tab === 'run' && $('rt-run')) { e.preventDefault(); rtRun(ds.obj); }
  else if (e.key.toLowerCase() === 's' && currentView === 'designer') {
    e.preventDefault();
    if (ds.tab === 'data' && ds.dataGrid.editing && dsDataPending() > 0) dsGridSave().catch(fail);
    else if (ds.obj) dsObjSave();
    else if (ds.design) dsSave();
  }
  else if (e.key.toLowerCase() === 's' && currentView === 'query') { e.preventDefault(); qSave(false).catch(fail); }
  else if (e.key.toLowerCase() === 's' && currentView === 'transfer' && !$('tr-save').disabled) { e.preventDefault(); trSave(e.shiftKey).catch(fail); }
  else if (e.key.toLowerCase() === 's' && currentView === 'pipeline') { e.preventDefault(); plSave().catch(fail); }
  else if (e.key === 'Enter' && currentView === 'query') { e.preventDefault(); qRun(e.shiftKey); }
  else if (e.key.toLowerCase() === 't' && !e.shiftKey && currentView === 'query') { e.preventDefault(); qNewTab(); }
  else if (e.key.toLowerCase() === 'f' && e.shiftKey && !e.altKey && currentView === 'query') { e.preventDefault(); qFormatActive(); }
  else if (e.shiftKey && (e.code === 'BracketLeft' || e.code === 'BracketRight') && currentView === 'query') { e.preventDefault(); qCycle(e.code === 'BracketRight' ? 1 : -1); }
  else if (e.key === 'Enter' && currentView === 'transfer' && !$('tr-options-card').hidden) { e.preventDefault(); $('tr-preview').click(); }
});

/* ------------------------------------------------------------- Progress */
let progressLog = [], progressStart = 0, progressTimer = null, progressLastEventAt = 0;
let progressMultiTable = false, progressSubStart = 0, progressSubStage = '';

function fmtElapsed(ms) {
  const s = Math.max(0, Math.floor(ms / 1000));
  const m = Math.floor(s / 60), rem = s % 60;
  return `${String(m).padStart(2, '0')}:${String(rem).padStart(2, '0')}`;
}

function appendProgressLog(msg) {
  progressLog.push(`${new Date().toLocaleTimeString('id-ID')}  ${msg}`);
  $('progress-log').textContent = progressLog.slice(-300).join('\n');
  $('progress-log').scrollTop = 1e9;
}

function setProgressSteps(stageKey) {
  const order = ['analisis', 'transfer', 'verifikasi'];
  const idx = stageKey === 'selesai' ? 3 : order.indexOf(stageKey);
  $$('#progress-sub-steps .pstep').forEach((el, i) => {
    el.classList.toggle('done', idx > i);
    el.classList.toggle('active', idx === i);
  });
}

function setBar(el, done, total, forceIndeterminate = false) {
  const ind = forceIndeterminate || !total;
  el.parentElement.classList.toggle('indeterminate', ind);
  el.style.width = ind ? '' : Math.min(100, (done / total) * 100).toFixed(1) + '%';
}

T.event.listen('progress', (ev) => {
  const p = ev.payload;
  if (p.stage === 'provision') {
    const el = $('prov-docker-live');
    if (el) {
      el.hidden = false;
      el.textContent = p.message;
    }
    return;
  }
  progressLastEventAt = Date.now();
  const hb = $('progress-heartbeat');
  if (hb) hb.hidden = true;

  const bar = $('progress-bar');
  const subWrap = $('progress-sub');
  const subBar = $('progress-sub-bar');

  if (p.stage === 'tabel' || p.stage === 'tabel_done') {
    progressMultiTable = true;
    const pct = p.total ? `${p.done} / ${p.total} (${Math.min(100, (p.done / p.total) * 100).toFixed(0)}%)` : '';
    $('progress-pct').textContent = pct;
    setBar(bar, p.done, p.total, false);
    if (p.stage === 'tabel') {
      progressSubStart = Date.now();
      progressSubStage = 'analisis';
      $('progress-msg').textContent = p.message;
      $('progress-eta').textContent = '';
      subWrap.hidden = false;
      $('progress-sub-title').textContent = p.message;
      $('progress-sub-msg').textContent = tt('prog.step_analyze', null, '1. Analisis');
      $('progress-sub-eta').textContent = '';
      setProgressSteps('analisis');
      setBar(subBar, 0, 0, true);
    } else {
      appendProgressLog(p.message);
    }
    return;
  }

  if (p.stage === 'data' || p.stage.startsWith('data:')) {
    const subStage = p.stage.startsWith('data:') ? p.stage.slice(5) : 'transfer';
    const sep = p.message.indexOf(' — ');
    const tblTitle = sep > 0 ? p.message.slice(0, sep) : ($('progress-sub-title').textContent || '');
    const subMsg = sep > 0 ? p.message.slice(sep + 3) : p.message;
    subWrap.hidden = false;
    if (tblTitle) $('progress-sub-title').textContent = tblTitle;
    $('progress-sub-msg').textContent = subMsg;

    const stepKey = (subStage === 'validasi' || subStage === 'analisis') ? 'analisis'
      : (subStage === 'transfer' || subStage === 'kosongkan') ? 'transfer'
        : (subStage === 'verifikasi' || subStage === 'selesai') ? subStage : 'transfer';
    if (subStage !== progressSubStage) {
      progressSubStage = subStage;
      if (subStage === 'transfer') progressSubStart = Date.now();
    }
    setProgressSteps(stepKey);

    if (subStage === 'transfer' && p.total > 0 && p.done > 0) {
      setBar(subBar, p.done, p.total, false);
      const el = Math.max(1, Date.now() - progressSubStart);
      const rate = p.done / el;
      const pct = Math.min(100, (p.done / p.total) * 100).toFixed(0);
      const rateLbl = `${fmt(Math.round(rate * 1000))} ${tt('prog.rows_sec', null, 'baris/dtk')}`;
      const etaTxt = tt('prog.eta_rem', { dur: dur(Math.round((p.total - p.done) / rate)) }, `sisa ±${dur(Math.round((p.total - p.done) / rate))}`);
      $('progress-sub-eta').textContent = `${pct}% · ${rateLbl} · ${etaTxt}`;
    } else {
      setBar(subBar, 0, 0, true);
      $('progress-sub-eta').textContent = '';
    }
    return;
  }

  if (progressMultiTable && (p.stage === 'fk' || p.stage === 'objek' || p.stage === 'selesai')) {
    subWrap.hidden = true;
  }
  const live = p.stage === 'transfer' || p.stage === 'bytes';
  setBar(bar, p.done, p.total, live && p.done === 0);
  $('progress-pct').textContent = p.total && !live ? `${p.done} / ${p.total}` : (p.total && p.done > 0 ? `${Math.min(100, (p.done / p.total) * 100).toFixed(0)}%` : '');
  $('progress-msg').textContent = p.message;
  if (p.total && p.done > 0 && live) {
    const el = Math.max(1, Date.now() - progressStart), rate = p.done / el;
    const speed = p.stage === 'bytes' ? `${bytes(Math.round(rate * 1000))}/dtk` : `${fmt(Math.round(rate * 1000))} ${tt('prog.rows_sec', null, 'baris/dtk')}`;
    const etaTxt = tt('prog.eta_rem', { dur: dur(Math.round((p.total - p.done) / rate)) }, `sisa ±${dur(Math.round((p.total - p.done) / rate))}`);
    $('progress-eta').textContent = `${speed} · ${etaTxt}`;
  } else $('progress-eta').textContent = '';
  if (!live) appendProgressLog(p.message);
});

function showProgress(title, msg = null) {
  msg = msg ?? L('Menyiapkan…', 'Preparing…');
  progressLog = [];
  progressStart = Date.now();
  progressLastEventAt = progressStart;
  progressMultiTable = false;
  progressSubStart = progressStart;
  progressSubStage = '';
  if (progressTimer) clearInterval(progressTimer);
  $('progress-title').textContent = title;
  $('progress-elapsed').textContent = '00:00';
  $('progress-pct').textContent = '';
  $('progress-msg').textContent = msg;
  $('progress-eta').textContent = '';
  $('progress-sub').hidden = true;
  $('progress-heartbeat').hidden = true;
  $('progress-log').textContent = '';
  setBar($('progress-bar'), 0, 0, true);
  setBar($('progress-sub-bar'), 0, 0, true);
  $('progress-cancel').disabled = false;
  $('progress').hidden = false;
  progressTimer = setInterval(() => {
    const now = Date.now();
    $('progress-elapsed').textContent = fmtElapsed(now - progressStart);
    const silentSec = Math.floor((now - progressLastEventAt) / 1000);
    const hb = $('progress-heartbeat');
    if (silentSec >= 4) {
      hb.hidden = false;
      hb.textContent = tt('prog.waiting_server', { sec: silentSec }, `⏳ Menunggu respons server… (${silentSec} dtk)`);
    } else {
      hb.hidden = true;
    }
  }, 1000);
}
const hideProgress = () => {
  if (progressTimer) { clearInterval(progressTimer); progressTimer = null; }
  $('progress').hidden = true;
};
$('progress-cancel').onclick = () => {
  cancelJob();
  $('progress-cancel').disabled = true;
  $('progress-msg').textContent = L('Membatalkan… query dihentikan lalu perubahan di-ROLLBACK.', 'Canceling… stopping query and rolling back changes.');
};

/* ------------------------------------------------------------- Koneksi */
let conns = [];
let editingId = null;
const connStatus = {};

async function loadConns() {
  conns = await api('list_connections');
  renderConnList();
  fillConnSelects();
  renderEnvIndicators();
  dsEnter().catch(() => {});   // explorer database di sidebar selalu tampil
}

const tlsMode = (c) => c.tls_mode || (c.tls ? 'insecure' : 'off');
const tlsBadge = (c) => ({
  verify: `<span class="badge ok" title="${esc(L('TLS, sertifikat & host diverifikasi', 'TLS, certificate & host verified'))}">🔒 TLS</span>`,
  verify_ca: `<span class="badge ok" title="${esc(L('TLS, rantai CA diverifikasi (nama host tidak)', 'TLS, CA chain verified (hostname not checked)'))}">🔒 TLS·CA</span>`,
  insecure: `<span class="badge warn" title="${esc(L('Terenkripsi tetapi sertifikat tidak diverifikasi — rentan penyadapan', 'Encrypted without certificate verification — vulnerable to MITM'))}">⚠ TLS</span>`,
  off: '',
}[tlsMode(c)]);
const TLS_HINT = {
  off: '⚠ Tanpa enkripsi: data & password terkirim apa adanya di jaringan. Aktifkan TLS bila server mendukung.',
  verify: '🔒 Paling aman. Untuk server dengan sertifikat internal, isi file CA.',
  verify_ca: '🔒 Rantai sertifikat diverifikasi dengan file CA; nama host/IP tidak dicek.',
  insecure: '⚠ Terenkripsi, tetapi siapa pun di jaringan bisa menyamar sebagai server (man-in-the-middle). Gunakan hanya sementara.',
};
function isLocalHostAddr(raw) {
  const h = String(raw || '').trim().toLowerCase().replace(/^\[|\]$/g, '');
  return !h || h === 'localhost' || h === '127.0.0.1' || h === '::1';
}
function tlsHint() {
  const f = $('conn-form'), m = f.tls_mode.value;
  $('tls-ca-wrap').hidden = m === 'off' || m === 'insecure';
  let txt = tt('tls.' + m, null, TLS_HINT[m] || '');
  const eng = (f.engine?.value || 'mariadb').toLowerCase();
  if (m === 'off' && eng !== 'sqlite' && !f.ssh_enabled?.checked && !isLocalHostAddr(f.host?.value)) {
    txt += L(' (Host remote terdeteksi — sangat disarankan mengaktifkan TLS atau SSH Tunnel.)', ' (Remote host detected — enabling TLS or an SSH Tunnel is strongly recommended.)');
  }
  $('tls-hint').textContent = txt;
  $('tls-hint').className = 'hint ' + (m === 'off' || m === 'insecure' ? 'danger-text' : '');
}
$('conn-form').tls_mode.addEventListener('change', tlsHint);
$('conn-form').host?.addEventListener('input', tlsHint);
$('conn-form').ssh_enabled?.addEventListener('change', tlsHint);

function roleBadge(r) {
  if (r === 'source') return `<span class="badge warn">${esc(tt('conn.role.source', null, 'SUMBER'))}</span>`;
  if (r === 'target') return `<span class="badge ok">${esc(tt('conn.role.target', null, 'TUJUAN'))}</span>`;
  return `<span class="badge">${esc(tt('conn.role.both', null, 'SUMBER/TUJUAN'))}</span>`;
}
const ENV_META = {
  prod: { labelKey: 'conn.env.prod', label: 'PRODUKSI', cls: 'err' },
  staging: { labelKey: 'conn.env.staging', label: 'STAGING', cls: 'warn' },
  dev: { labelKey: 'conn.env.dev', label: 'LOKAL/DEV', cls: 'ok' },
};
function envLabel(env) {
  const m = ENV_META[env];
  return m ? tt(m.labelKey, null, m.label) : '';
}
function envBadge(env) {
  const m = ENV_META[env];
  return m ? `<span class="env-pill ${m.cls}"><i></i>${esc(envLabel(env))}</span>` : '';
}

const CONN_COLORS = new Set(['red', 'orange', 'amber', 'green', 'blue', 'purple', 'slate']);
let connGroups = ls.get('conn_groups', {});
if (!connGroups || typeof connGroups !== 'object') connGroups = {};
const saveConnGroups = () => ls.set('conn_groups', connGroups);
function groupColor(name) {
  const g = (name || '').trim();
  const col = g ? (connGroups[g]?.color || '') : '';
  return CONN_COLORS.has(col) ? col : '';
}
function connColor(c) {
  if (!c) return '';
  const gc = groupColor(c.group);
  if (gc) return gc;
  if (c.color && CONN_COLORS.has(c.color)) return c.color;
  if (c.env === 'prod') return 'red';
  if (c.env === 'staging') return 'orange';
  if (c.env === 'dev') return 'green';
  return '';
}
const connColorClass = (c) => { const col = connColor(c); return col ? 'c-' + col : ''; };
const isDangerConn = (c) => Boolean(c && (c.env === 'prod' || connColor(c) === 'red'));
function connTagBadge(c) {
  if (!c?.tag) return '';
  const cc = connColorClass(c);
  return `<span class="badge conn-tag ${cc}">${esc(c.tag)}</span>`;
}
function roBadge(c) {
  if (!c?.read_only) return '';
  return `<span class="badge ro-badge">🔒 ${esc(tt('conn.ro_badge', null, 'HANYA BACA'))}</span>`;
}

function renderTgtWarn(elId, connId) {
  const el = $(elId);
  if (!el) return;
  const c = conns.find((x) => x.id === connId);
  if (!c) { el.hidden = true; el.innerHTML = ''; return; }
  if (c.read_only) {
    el.className = 'tgt-warn-bar is-ro';
    el.textContent = tt('conn.warn_ro', { name: c.name }, `🔒 Koneksi "${c.name}" Read-Only.`);
    el.hidden = false;
  } else if (isDangerConn(c)) {
    const reasons = [];
    if (c.env === 'prod') reasons.push(envLabel('prod'));
    if (c.color === 'red' && c.env !== 'prod') reasons.push('RED');
    if (c.tag) reasons.push(c.tag);
    el.className = 'tgt-warn-bar is-danger';
    el.textContent = tt('conn.warn_danger', { name: c.name, reason: reasons.join(' · ') }, `⚠ Koneksi "${c.name}" kritis.`);
    el.hidden = false;
  } else {
    el.hidden = true;
    el.innerHTML = '';
  }
}

function updateAllTgtWarns() {
  renderTgtWarn('tr-tgt-warn', $('tr-tgt')?.value);
  renderTgtWarn('clone-tgt-warn', $('clone-tgt')?.value);
  renderTgtWarn('merge-tgt-warn', $('merge-tgt')?.value);
  renderTgtWarn('dt-tgt-warn', $('dt-tgt')?.value);
  renderTgtWarn('dump-im-warn', $('dump-im-conn')?.value);
  renderTgtWarn('tab-im-warn', $('tab-im-conn')?.value);
}

function syncQueryReadOnlyUi(c) {
  const qm = $('q-mode'), warn = $('q-ro-warn');
  if (!qm) return;
  const isRo = Boolean(c?.read_only);
  const optTx = qm.querySelector('option[value="tx"]');
  const optAuto = qm.querySelector('option[value="auto"]');
  if (optTx) optTx.disabled = isRo;
  if (optAuto) optAuto.disabled = isRo;
  if (isRo && qm.value !== 'read') {
    qm.value = 'read';
    if (typeof qs === 'object' && qs) qs.mode = 'read';
    if (typeof qModeClass === 'function') qModeClass();
  }
  if (warn) {
    warn.hidden = !isRo;
    warn.textContent = isRo ? tt('conn.query_ro_note', null, '🔒 Koneksi Read-Only: hanya query baca diizinkan.') : '';
  }
}

function renderEnvIndicators() {
  const dsBar = $('ds-env-bar');
  if (dsBar) {
    const dc = conns.find((x) => x.id === ds.conn);
    const dm = ENV_META[dc?.env];
    const cc = connColorClass(dc);
    if (dc && (dm || dc.read_only || cc || dc.tag)) {
      const cls = dm ? dm.cls : dc.read_only ? 'ro' : 'custom';
      const parts = [];
      if (dm) parts.push(envLabel(dc.env));
      if (dc.tag) parts.push(dc.tag);
      if (dc.read_only) parts.push('🔒 ' + tt('conn.ro_badge', null, 'HANYA BACA'));
      parts.push(dc.name);
      dsBar.className = `env-bar ${cls} ${cc}`;
      dsBar.innerHTML = `<i></i><span>${esc(parts.join(' · '))}</span>`;
      dsBar.hidden = false;
    } else dsBar.hidden = true;
  }
  const qp = $('q-env-pill');
  const qc = conns.find((x) => x.id === ($('q-conn')?.value || qs?.conn));
  if (qp) {
    const qm = ENV_META[qc?.env];
    if (qm) {
      qp.className = 'env-pill ' + qm.cls;
      qp.innerHTML = `<i></i>${esc(envLabel(qc.env))}${qc.read_only ? ' · 🔒 RO' : ''}`;
      qp.hidden = false;
    } else if (qc?.read_only) {
      qp.className = 'env-pill';
      qp.innerHTML = `🔒 ${esc(tt('conn.ro_badge', null, 'HANYA BACA'))}`;
      qp.hidden = false;
    } else qp.hidden = true;
  }
  syncQueryReadOnlyUi(qc);
  updateAllTgtWarns();
  if (typeof diffUpdateEnv === 'function') diffUpdateEnv();
  if (typeof monUpdateEnv === 'function') monUpdateEnv();
}
const connEngine = (c) => (c?.engine || 'mariadb').toLowerCase();
const isMysqlFamily = (c) => ['mariadb', 'mysql'].includes(connEngine(c));
const isPgConn = (c) => connEngine(c) === 'postgres';
/* Engine yang punya editor struktur tabel (DB Designer). SQLite masih hanya-baca. */
const hasDesigner = (c) => isMysqlFamily(c) || isPgConn(c);
const dsPg = () => isPgConn(connById(ds.conn));
const ENGINE_LABEL = { mariadb: 'MariaDB', mysql: 'MySQL', postgres: 'PostgreSQL', sqlite: 'SQLite' };
const engineBadge = (c) => {
  const e = connEngine(c);
  return `<span class="badge eng-${esc(e)}">${esc(ENGINE_LABEL[e] || e)}</span>`;
};
const connById = (id) => conns.find((x) => x.id === id);
const qidFor = (n, connId = ds.conn) => {
  const c = connById(connId);
  if (c && !isMysqlFamily(c)) return '"' + String(n).replace(/"/g, '""') + '"';
  return '`' + String(n).replace(/`/g, '``') + '`';
};
const connLabel = (c) => {
  const prefix = `${c.read_only ? '🔒 ' : ''}${c.tag ? `[${c.tag}] ` : ''}`;
  return connEngine(c) === 'sqlite' ? `${prefix}${c.name} — SQLite (${c.host})` : `${prefix}${c.name} — ${c.host}:${c.port}`;
};

function syncConnEngineUi(resetDefaults = false) {
  const f = $('conn-form');
  const eng = f.engine.value || 'mariadb';
  const isSq = eng === 'sqlite';
  const isPg = eng === 'postgres';
  $('conn-host-lbl').textContent = isSq ? tt('conn.sqlite_file', null, 'File SQLite (.db / .sqlite)') : tt('conn.host', null, 'Host / IP');
  f.host.placeholder = isSq ? '/Users/…/database.sqlite' : '127.0.0.1';
  $('conn-sqlite-browse').hidden = !isSq;
  $('conn-port-wrap').hidden = isSq;
  $('conn-auth-row').hidden = isSq;
  $('conn-db-wrap').hidden = isSq;
  $('conn-tls-row').hidden = isSq;
  $('tls-hint').hidden = isSq;
  if ($('conn-ssh-section')) $('conn-ssh-section').hidden = isSq;
  f.port.required = !isSq;
  f.user.required = !isSq;
  $('conn-db-lbl').innerHTML = isPg
    ? `${esc(L('Database', 'Database'))} <span class="hint">${esc(tt('conn.db_schema_hint', null, '(default: postgres)'))}</span>`
    : `${esc(tt('conn.default_db', null, 'Database default'))} <span class="hint">${esc(tt('common.optional', null, '(opsional)'))}</span>`;
  f.default_db.placeholder = isPg ? 'postgres' : tt('conn.default_db_ph', null, 'mis. my_database');
  if (resetDefaults) {
    if (eng === 'postgres') {
      if (!f.port.value || f.port.value === '3306') f.port.value = 5432;
      if (!f.user.value || f.user.value === 'root') f.user.value = 'postgres';
    } else if (eng === 'mariadb' || eng === 'mysql') {
      if (!f.port.value || f.port.value === '5432') f.port.value = 3306;
      if (!f.user.value || f.user.value === 'postgres') f.user.value = 'root';
    }
  }
  if (!isSq) tlsHint();
  syncSshUi();
}

function syncSshUi() {
  const f = $('conn-form');
  if (!f?.ssh_enabled) return;
  const isSq = (f.engine.value || 'mariadb') === 'sqlite';
  const on = !isSq && Boolean(f.ssh_enabled.checked);
  if ($('conn-ssh-fields')) $('conn-ssh-fields').hidden = !on;
  const auth = f.ssh_auth?.value || 'key';
  if ($('ssh-key-wrap')) $('ssh-key-wrap').hidden = auth !== 'key';
  if ($('ssh-pass-wrap')) $('ssh-pass-wrap').hidden = auth === 'agent';
  if ($('ssh-pass-lbl')) {
    $('ssh-pass-lbl').textContent = auth === 'password'
      ? tt('conn.ssh_password', null, 'Password SSH')
      : tt('conn.ssh_passphrase', null, 'Passphrase key');
  }
  if (f.ssh_pass) f.ssh_pass.placeholder = tt('conn.ssh_pass_keep', null, '(kosong = tidak diubah / tanpa passphrase)');
  if (f.ssh_host) f.ssh_host.required = on;
  if (f.ssh_user) f.ssh_user.required = on;
  if (f.ssh_key_path) f.ssh_key_path.required = on && auth === 'key';
  if ($('ssh-hint')) {
    const key = auth === 'password' ? 'conn.ssh_hint_password' : auth === 'agent' ? 'conn.ssh_hint_agent' : 'conn.ssh_hint_key';
    $('ssh-hint').textContent = tt(key, null, '');
  }
}

$('conn-form').ssh_enabled?.addEventListener('change', syncSshUi);
$('conn-form').ssh_auth?.addEventListener('change', syncSshUi);
if ($('conn-ssh-key-browse')) {
  $('conn-ssh-key-browse').onclick = async () => {
    const picked = await nativeFileDialog('open', { title: tt('conn.ssh_key_path', null, 'Pilih Private Key SSH') });
    if (picked && $('conn-form').ssh_key_path) $('conn-form').ssh_key_path.value = picked;
  };
}
if ($('ssh-pass-toggle')) {
  $('ssh-pass-toggle').onclick = () => {
    const p = $('conn-form').ssh_pass;
    if (p) p.type = p.type === 'password' ? 'text' : 'password';
  };
}

const sshBadge = (c) => (c?.ssh_enabled && c.ssh_host
  ? `<span class="badge ssh-badge" title="SSH Tunnel: ${esc(c.ssh_user || '')}@${esc(c.ssh_host)}:${esc(c.ssh_port || 22)}">🔐 SSH</span>`
  : '');

$('conn-form').engine.addEventListener('change', () => syncConnEngineUi(true));
$('conn-sqlite-browse').onclick = async () => {
  const picked = await nativeFileDialog('open', {
    title: 'Pilih file SQLite',
    filters: [{ name: 'SQLite Database', extensions: ['db', 'sqlite', 'sqlite3', 'db3'] }],
  });
  if (picked) $('conn-form').host.value = picked;
};

let connFilterMode = 'all';
const collapsedConnGroups = new Set();

function syncColorSwatches(val) {
  const box = $('conn-color-swatches');
  if (!box) return;
  box.querySelectorAll('.swatch').forEach((b) => b.classList.toggle('active', b.dataset.color === (val || '')));
}

function groupConns(arr, { includeEmpty = false } = {}) {
  const knownEmpty = includeEmpty ? Object.keys(connGroups).map((k) => k.trim()).filter(Boolean) : [];
  const hasAnyGroup = arr.some((c) => (c.group || '').trim() !== '') || knownEmpty.length > 0;
  if (!hasAnyGroup) return [{ group: '', items: arr }];
  const map = new Map();
  for (const g of knownEmpty) {
    if (!map.has(g)) map.set(g, []);
  }
  for (const c of arr) {
    const g = (c.group || '').trim();
    if (!map.has(g)) map.set(g, []);
    map.get(g).push(c);
  }
  const named = [...map.keys()].filter(Boolean).sort((a, b) => a.localeCompare(b));
  const out = named.map((g) => ({ group: g, items: map.get(g) }));
  if (map.has('') || (includeEmpty && named.length > 0)) {
    out.push({ group: '', items: map.get('') || [] });
  }
  return out;
}

function renderConnList() {
  const list = $('conn-list');
  const dl = $('conn-group-list');
  if (dl) {
    const uniqGroups = [...new Set([
      ...conns.map((c) => (c.group || '').trim()).filter(Boolean),
      ...Object.keys(connGroups).map((g) => g.trim()).filter(Boolean),
    ])].sort((a, b) => a.localeCompare(b));
    dl.innerHTML = uniqGroups.map((g) => `<option value="${esc(g)}"></option>`).join('');
  }
  const qv = ($('conn-filter')?.value || '').toLowerCase().trim();
  const filtered = conns.filter((c) => {
    if (connFilterMode === 'danger' && !isDangerConn(c)) return false;
    if (connFilterMode === 'ro' && !c.read_only) return false;
    if (!qv) return true;
    const hay = `${c.name} ${c.group || ''} ${c.tag || ''} ${c.host} ${c.default_db || ''} ${connEngine(c)}`.toLowerCase();
    return hay.includes(qv);
  });

  const renderItem = (c) => {
    const isSq = connEngine(c) === 'sqlite';
    const sub = isSq ? c.host : `${c.user}@${c.host}:${c.port}${c.default_db ? ' / ' + c.default_db : ''}`;
    const cc = connColorClass(c);
    const badges = [engineBadge(c), envBadge(c.env), connTagBadge(c), roBadge(c), roleBadge(c.role), isSq ? '' : sshBadge(c), isSq ? '' : tlsBadge(c)].filter(Boolean).join('');
    return `
    <div class="item conn-item ${cc} ${cc ? 'has-color' : ''} ${c.id === editingId ? 'active' : ''}" data-id="${esc(c.id)}">
      ${cc ? '<span class="conn-rail" aria-hidden="true"></span>' : ''}
      <span class="dot ${connStatus[c.id] || ''}" title="${connStatus[c.id] === 'ok' ? 'Connected' : connStatus[c.id] === 'err' ? 'Error' : 'Untested'}"></span>
      <div class="grow">
        <div class="conn-name" title="${esc(c.name)}">${esc(c.name)}</div>
        <div class="conn-badges">${badges}</div>
        <div class="s" title="${esc(sub)}">${esc(sub)}</div>
      </div>
      <div class="conn-acts">
        <button class="btn icon ghost refresh-btn" data-refresh="${esc(c.id)}" title="${esc(tt('exp.refresh_conn', null, 'Segarkan koneksi ini'))}" aria-label="${esc(c.name)}">↻</button>
        <button class="btn icon ghost" data-cmenu="${esc(c.id)}" title="${esc(tt('conn.move_group', null, 'Grup / Warna / Tag'))}" aria-label="${esc(c.name)} menu">⋯</button>
      </div>
    </div>`;
  };

  const hasEmptyGroups = !qv && connFilterMode === 'all' && Object.keys(connGroups).length > 0;
  if (!conns.length && !hasEmptyGroups) {
    list.innerHTML = `<div class="empty">${tt('conn.empty', null, 'Belum ada koneksi.')}</div>`;
    return;
  }
  if (!filtered.length && !hasEmptyGroups) {
    list.innerHTML = `<div class="empty">${esc(tt('conn.empty_filter', null, 'Tidak ada koneksi yang cocok.'))}</div>`;
    return;
  }

  const sections = groupConns(filtered, { includeEmpty: !qv && connFilterMode === 'all' });
  if (sections.length === 1 && !sections[0].group) {
    list.innerHTML = sections[0].items.map(renderItem).join('');
  } else {
    list.innerHTML = sections.map((sec) => {
      const gKey = sec.group || '__ungrouped__';
      const label = sec.group || tt('conn.ungrouped', null, 'Tanpa Grup');
      const gCol = groupColor(sec.group);
      const gCls = gCol ? 'c-' + gCol : '';
      const collapsed = !qv && collapsedConnGroups.has(gKey);
      const body = collapsed
        ? ''
        : sec.items.length
          ? sec.items.map(renderItem).join('')
          : `<div class="conn-empty-drop">${esc(tt('conn.group_empty_drop', null, 'Kosong — seret koneksi ke sini'))}</div>`;
      return `<div class="conn-group-box" data-grp-drop="${esc(sec.group)}">
        <div class="conn-group-hdr ${gCls}" data-conn-grp="${esc(gKey)}" data-grp-name="${esc(sec.group)}" title="${sec.group ? esc(tt('conn.group_menu_tip', null, 'Klik kanan: warna / ubah nama / hapus')) : ''}">
          <span class="grp-title">${collapsed ? '▸' : '▾'}${gCol ? '<span class="grp-color-dot"></span>' : ''}${esc(label)}</span>
          <span class="grp-acts">
            ${sec.group ? `<button type="button" class="grp-btn" data-grp-menu="${esc(sec.group)}" title="${esc(tt('conn.group_menu_tip', null, 'Warna / Ganti nama / Hapus'))}">⋯</button>` : ''}
            <span class="cnt">${sec.items.length}</span>
          </span>
        </div>
        ${body}
      </div>`;
    }).join('');
  }

  $$('.conn-group-hdr', list).forEach((hdr) => {
    hdr.addEventListener('click', (e) => {
      const gm = e.target.closest('[data-grp-menu]');
      if (gm) {
        e.stopPropagation();
        const rect = gm.getBoundingClientRect();
        openGroupContextMenu(rect.right - 160, rect.bottom + 4, gm.dataset.grpMenu);
        return;
      }
      const k = hdr.dataset.connGrp;
      if (collapsedConnGroups.has(k)) collapsedConnGroups.delete(k); else collapsedConnGroups.add(k);
      renderConnList();
    });
    hdr.addEventListener('contextmenu', (e) => {
      const g = hdr.dataset.grpName;
      if (!g) return;
      e.preventDefault();
      e.stopPropagation();
      openGroupContextMenu(e.clientX, e.clientY, g);
    });
  });

  $$('.item', list).forEach((el) => {
    el.addEventListener('contextmenu', (e) => {
      e.preventDefault();
      e.stopPropagation();
      openConnContextMenu(e.clientX, e.clientY, el.dataset.id);
    });
    el.addEventListener('click', (e) => {
      if (justDraggedConn) return;
      const r = e.target.closest('[data-refresh]');
      if (r) { e.stopPropagation(); busy(r, () => refreshConn(r.dataset.refresh)); return; }
      const cm = e.target.closest('[data-cmenu]');
      if (cm) {
        e.stopPropagation();
        const rect = cm.getBoundingClientRect();
        openConnContextMenu(rect.right - 160, rect.bottom + 4, cm.dataset.cmenu);
        return;
      }
      editConn(el.dataset.id);
    });
  });
}

let justDraggedConn = false;
(function initConnPointerDrag() {
  const list = $('conn-list');
  if (!list) return;
  let drag = null;
  const setOverBox = (box) => {
    if (drag?.overBox && drag.overBox !== box) drag.overBox.classList.remove('drag-over');
    if (drag) drag.overBox = box || null;
    if (box) box.classList.add('drag-over');
  };
  const cleanup = () => {
    if (!drag) return;
    drag.el?.classList.remove('dragging');
    drag.ghost?.remove();
    setOverBox(null);
    document.body.classList.remove('conn-dragging');
    drag = null;
  };
  list.addEventListener('pointerdown', (e) => {
    if (e.button !== 0 || e.target.closest('button, .conn-acts')) return;
    const el = e.target.closest('.item.conn-item[data-id]');
    if (!el || !list.querySelector('.conn-group-box')) return;
    const c = conns.find((x) => x.id === el.dataset.id);
    if (!c) return;
    drag = {
      id: c.id,
      name: c.name,
      origGroup: (c.group || '').trim(),
      el,
      startX: e.clientX,
      startY: e.clientY,
      active: false,
      ghost: null,
      overBox: null,
    };
  });
  window.addEventListener('pointermove', (e) => {
    if (!drag) return;
    if (!drag.active) {
      if (Math.hypot(e.clientX - drag.startX, e.clientY - drag.startY) < 6) return;
      drag.active = true;
      drag.el.classList.add('dragging');
      document.body.classList.add('conn-dragging');
      const g = document.createElement('div');
      g.className = 'conn-drag-ghost';
      g.textContent = drag.name;
      document.body.appendChild(g);
      drag.ghost = g;
    }
    if (drag.ghost) {
      drag.ghost.style.left = `${Math.min(window.innerWidth - 180, e.clientX + 12)}px`;
      drag.ghost.style.top = `${Math.min(window.innerHeight - 40, e.clientY + 10)}px`;
    }
    const under = document.elementsFromPoint(e.clientX, e.clientY);
    const box = under.find((n) => n.classList?.contains('conn-group-box'));
    setOverBox(box || null);
  });
  const finishDrag = () => {
    if (!drag) return;
    const { active, id, origGroup, overBox } = drag;
    cleanup();
    if (!active) return;
    justDraggedConn = true;
    setTimeout(() => { justDraggedConn = false; }, 50);
    if (overBox) {
      const targetGroup = (overBox.dataset.grpDrop ?? '').trim();
      if (targetGroup !== origGroup) {
        const msg = targetGroup
          ? tt('conn.group_moved', { group: targetGroup }, `Dipindah ke "${targetGroup}".`)
          : tt('conn.group_cleared', null, 'Dikeluarkan dari grup.');
        quickUpdateConn(id, { group: targetGroup }, msg).catch(fail);
      }
    }
  };
  window.addEventListener('pointerup', finishDrag);
  window.addEventListener('pointercancel', cleanup);
})();

async function createConnGroupDialog() {
  const colors = ['', 'red', 'orange', 'amber', 'green', 'blue', 'purple', 'slate'];
  let pickedColor = '';
  const ok = await dialog({
    title: tt('conn.create_group_title', null, 'Buat Grup Koneksi Baru'),
    body: `
      <label>${esc(tt('conn.create_group_name', null, 'Nama grup / folder'))}
        <input id="ncg-name" placeholder="mis. Produksi, Client A, Staging" maxlength="48" autocomplete="off">
      </label>
      <div style="margin-top:10px">
        <span class="lbl-inline">${esc(tt('conn.create_group_color', null, 'Warna grup'))}</span>
        <div class="color-swatches" id="ncg-swatches">
          ${colors.map((col) => `<button type="button" class="swatch ${col ? 'c-' + col : 'swatch-none'} ${col === '' ? 'active' : ''}" data-ncg-color="${col}" title="${col || 'Auto'}"></button>`).join('')}
        </div>
      </div>`,
    yes: tt('common.save', null, 'Simpan'),
    onOpen: () => {
      $$('[data-ncg-color]').forEach((b) => {
        b.onclick = () => {
          pickedColor = b.dataset.ncgColor || '';
          $$('[data-ncg-color]').forEach((x) => x.classList.toggle('active', x === b));
        };
      });
      $('ncg-name')?.focus();
    },
  });
  if (!ok) return;
  const name = $('ncg-name').value.trim();
  if (!name) return;
  connGroups[name] = { color: pickedColor };
  saveConnGroups();
  renderConnList();
  fillConnSelects();
  renderEnvIndicators();
  toast(tt('conn.group_created', { group: name }, `Grup "${name}" dibuat.`), 'ok');
}

function setGroupColor(groupName, color) {
  const g = (groupName || '').trim();
  if (!g) return;
  connGroups[g] = { ...(connGroups[g] || {}), color: color || '' };
  saveConnGroups();
  renderConnList();
  fillConnSelects();
  renderEnvIndicators();
  if (currentView === 'home') renderHome().catch(() => {});
  toast(tt('conn.group_color_updated', null, 'Warna grup diperbarui.'), 'ok');
}

async function deleteConnGroup(groupName) {
  const g = (groupName || '').trim();
  if (!g) return;
  const targets = conns.filter((c) => (c.group || '').trim() === g);
  if (targets.length) {
    const ok = await dialog({
      title: tt('conn.group_delete_btn', null, 'Hapus grup'),
      body: `<p>${esc(tt('conn.group_delete_confirm', { group: g }, `Hapus grup "${g}"?`))}</p>`,
      yes: tt('common.delete', null, 'Hapus'),
      danger: true,
    });
    if (!ok) return;
    for (const c of targets) {
      await api('save_connection', { conn: { ...c, pass: '', ssh_pass: '', group: '' } });
    }
  }
  delete connGroups[g];
  saveConnGroups();
  await loadConns();
  if (editingId) editConn(editingId);
  toast(tt('conn.group_deleted', { group: g }, `Grup "${g}" dihapus.`), 'ok');
}

function openGroupContextMenu(x, y, groupName) {
  const curCol = groupColor(groupName);
  const colors = ['', 'red', 'orange', 'amber', 'green', 'blue', 'purple', 'slate'];
  const swatchHtml = `<div class="ctx-swatches" title="${esc(tt('conn.create_group_color', null, 'Warna grup'))}">
    ${colors.map((col) => `<button type="button" class="swatch ${col ? 'c-' + col : 'swatch-none'} ${curCol === col ? 'active' : ''}" data-ctx-grp-color="${col}" data-ctx-grp-name="${esc(groupName)}" title="${col || 'Auto'}"></button>`).join('')}
  </div>`;
  openCtxMenu(x, y, groupName, [
    { html: swatchHtml },
    '-',
    { label: tt('conn.rename_group', null, 'Ganti nama grup'), run: () => renameConnGroup(groupName) },
    { label: tt('conn.group_delete_btn', null, 'Hapus grup'), danger: true, run: () => deleteConnGroup(groupName) },
  ]);
}

async function quickUpdateConn(connId, patch, okToast = '') {
  const c = conns.find((x) => x.id === connId);
  if (!c) return;
  const payload = { ...c, pass: '', ssh_pass: '', ...patch };
  const saved = await api('save_connection', { conn: payload });
  await loadConns();
  if (editingId === connId) editConn(saved.id);
  if (okToast) toast(okToast, 'ok');
}

async function promptConnGroup(connId, initialGroup) {
  const uniqGroups = [...new Set(conns.map((x) => (x.group || '').trim()).filter(Boolean))].sort((a, b) => a.localeCompare(b));
  const ok = await dialog({
    title: tt('conn.move_group', null, 'Pindah ke Grup'),
    body: `<label>${esc(tt('conn.group_prompt', null, 'Nama grup / folder:'))}
      <input id="cg-input" list="conn-group-list" value="${esc(initialGroup || '')}" placeholder="mis. Produksi" autocomplete="off">
    </label>
    ${uniqGroups.length ? `<div class="actions tight" style="margin-top:8px">${uniqGroups.map((g) => `<button type="button" class="btn small ghost" data-cg-pick="${esc(g)}">${esc(g)}</button>`).join('')}</div>` : ''}`,
    yes: tt('common.save', null, 'Simpan'),
    onOpen: () => {
      $$('[data-cg-pick]').forEach((b) => { b.onclick = () => { $('cg-input').value = b.dataset.cgPick; $('cg-input').focus(); }; });
      $('cg-input')?.focus();
      $('cg-input')?.select();
    },
  });
  if (!ok) return;
  const g = $('cg-input').value.trim();
  if (connId) {
    await quickUpdateConn(connId, { group: g }, g ? tt('conn.group_moved', { group: g }) : tt('conn.group_cleared'));
  } else {
    editConn(null);
    if ($('conn-form').group) $('conn-form').group.value = g;
    $('conn-form').name?.focus();
  }
}

async function promptConnTag(connId) {
  const c = conns.find((x) => x.id === connId);
  if (!c) return;
  const ok = await dialog({
    title: tt('conn.set_tag', null, 'Ubah Label / Tag'),
    body: `<label>${esc(tt('conn.tag_prompt', null, 'Label singkat:'))}<input id="ct-input" maxlength="24" value="${esc(c.tag || '')}" placeholder="KRITIS / PRIMARY / REPORTING" autocomplete="off"></label>`,
    yes: tt('common.save', null, 'Simpan'),
    onOpen: () => { $('ct-input')?.focus(); $('ct-input')?.select(); },
  });
  if (!ok) return;
  await quickUpdateConn(connId, { tag: $('ct-input').value.trim() }, tt('conn.tag_updated'));
}

async function renameConnGroup(oldName) {
  const ok = await dialog({
    title: tt('conn.rename_group', null, 'Ganti nama grup'),
    body: `<label>${esc(tt('conn.rename_group_prompt', { old: oldName }, `Nama baru untuk "${oldName}":`))}
      <input id="cgr-input" value="${esc(oldName)}" maxlength="60" autocomplete="off"></label>`,
    yes: tt('common.save', null, 'Simpan'),
    onOpen: () => { $('cgr-input')?.focus(); $('cgr-input')?.select(); },
  });
  if (!ok) return;
  const nextName = $('cgr-input').value.trim();
  if (nextName === oldName) return;
  if (oldName && Object.prototype.hasOwnProperty.call(connGroups, oldName)) {
    const meta = connGroups[oldName];
    delete connGroups[oldName];
    if (nextName) connGroups[nextName] = meta;
    saveConnGroups();
  }
  const targets = conns.filter((c) => (c.group || '').trim() === oldName);
  for (const c of targets) {
    await api('save_connection', { conn: { ...c, pass: '', ssh_pass: '', group: nextName } });
  }
  await loadConns();
  if (editingId) editConn(editingId);
  toast(tt('conn.group_renamed', { n: targets.length, group: nextName || tt('conn.ungrouped') }), 'ok');
}

function openConnContextMenu(x, y, connId) {
  const c = conns.find((item) => item.id === connId);
  if (!c) return;
  const colors = ['', 'red', 'orange', 'amber', 'green', 'blue', 'purple', 'slate'];
  const swatchHtml = `<div class="ctx-swatches" title="${esc(tt('conn.color', null, 'Warna penanda'))}">
    ${colors.map((col) => `<button type="button" class="swatch ${col ? 'c-' + col : 'swatch-none'} ${(c.color || '') === col ? 'active' : ''}" data-ctx-color="${col}" data-ctx-conn="${esc(c.id)}" title="${col || 'Auto'}"></button>`).join('')}
  </div>`;
  openCtxMenu(x, y, c.name, [
    { html: swatchHtml },
    '-',
    { label: tt('conn.move_group', null, 'Pindah ke Grup…'), run: () => promptConnGroup(c.id, c.group || '') },
    { label: tt('conn.set_tag', null, 'Ubah Label / Tag…'), run: () => promptConnTag(c.id) },
    { label: tt(c.read_only ? 'conn.ro_disable' : 'conn.ro_enable', null, 'Toggle Read-Only'), run: () => quickUpdateConn(c.id, { read_only: !c.read_only }, tt('conn.ro_toggled', { state: !c.read_only ? 'ON' : 'OFF' })) },
    '-',
    { label: tt('conn.test_btn', null, '⚡ Tes Koneksi'), run: () => { editConn(c.id); $('conn-test')?.click(); } },
    { label: tt('common.duplicate', null, 'Duplikat'), run: () => { editConn(c.id); $('conn-dup')?.click(); } },
    { label: tt('common.delete', null, 'Hapus'), danger: true, run: () => { editConn(c.id); $('conn-delete')?.click(); } },
  ]);
}

function fillConnSelects() {
  const sections = groupConns(conns);
  const useGroups = sections.some((s) => s.group !== '');
  const optHtml = (c) => `<option value="${esc(c.id)}" data-color="${esc(connColor(c))}" data-danger="${isDangerConn(c) ? '1' : ''}" data-ro="${c.read_only ? '1' : ''}">${esc(connLabel(c))}</option>`;
  const optionsHtml = useGroups
    ? sections.map((s) => `<optgroup label="${esc(s.group || tt('conn.ungrouped', null, 'Tanpa Grup'))}" data-color="${esc(groupColor(s.group))}">${s.items.map(optHtml).join('')}</optgroup>`).join('')
    : conns.map(optHtml).join('');
  $$('.conn-select').forEach((sel) => {
    const first = sel.dataset.optional
      ? `<option value="">${esc(tt('common.none', null, '— tidak ada —'))}</option>`
      : `<option value="">${esc(tt('common.choose_conn', null, 'Pilih koneksi…'))}</option>`;
    const prev = sel.value;
    setOptions(sel, first + optionsHtml, prev);
  });
}

function formData() {
  const f = $('conn-form');
  const engine = f.engine.value || 'mariadb';
  const isSq = engine === 'sqlite';
  const defPort = engine === 'postgres' ? 5432 : 3306;
  return {
    id: f.id.value, name: f.name.value.trim(), engine, host: f.host.value.trim(),
    port: isSq ? 0 : (Number(f.port.value) || defPort),
    user: isSq ? '' : f.user.value.trim(), pass: isSq ? '' : f.pass.value,
    default_db: isSq ? '' : f.default_db.value.trim(), role: f.role.value,
    env: f.env.value, tls_mode: isSq ? 'off' : f.tls_mode.value, tls_ca: isSq ? '' : f.tls_ca.value.trim(),
    tls: !isSq && f.tls_mode.value !== 'off',
    group: f.group ? f.group.value.trim() : '',
    tag: f.tag ? f.tag.value.trim() : '',
    color: f.color ? (f.color.value || '') : '',
    read_only: Boolean(f.read_only?.checked),
    ssh_enabled: !isSq && Boolean(f.ssh_enabled?.checked),
    ssh_host: isSq ? '' : (f.ssh_host?.value.trim() || ''),
    ssh_port: isSq ? 0 : (Number(f.ssh_port?.value) || 22),
    ssh_user: isSq ? '' : (f.ssh_user?.value.trim() || ''),
    ssh_auth: isSq ? 'key' : (f.ssh_auth?.value || 'key'),
    ssh_key_path: isSq ? '' : (f.ssh_key_path?.value.trim() || ''),
    ssh_strict_host: isSq ? 'accept-new' : (f.ssh_strict_host?.value || 'accept-new'),
    ssh_pass: isSq ? '' : (f.ssh_pass?.value || ''),
  };
}

function editConn(id) {
  const c = conns.find((x) => x.id === id);
  const f = $('conn-form');
  editingId = c ? c.id : null;
  f.reset();
  f.id.value = c?.id || '';
  if (c) {
    f.engine.value = connEngine(c);
    f.name.value = c.name; f.host.value = c.host; f.port.value = c.port || (f.engine.value === 'postgres' ? 5432 : 3306);
    f.user.value = c.user || '';
    f.default_db.value = c.default_db || ''; f.role.value = c.role || 'both';
    f.env.value = c.env || '';
    f.tls_mode.value = tlsMode(c); f.tls_ca.value = c.tls_ca || '';
    if (f.group) f.group.value = c.group || '';
    if (f.tag) f.tag.value = c.tag || '';
    if (f.color) f.color.value = c.color || '';
    if (f.read_only) f.read_only.checked = Boolean(c.read_only);
    if (f.ssh_enabled) f.ssh_enabled.checked = Boolean(c.ssh_enabled);
    if (f.ssh_host) f.ssh_host.value = c.ssh_host || '';
    if (f.ssh_port) f.ssh_port.value = c.ssh_port || 22;
    if (f.ssh_user) f.ssh_user.value = c.ssh_user || '';
    if (f.ssh_auth) f.ssh_auth.value = c.ssh_auth || 'key';
    if (f.ssh_key_path) f.ssh_key_path.value = c.ssh_key_path || '';
    if (f.ssh_strict_host) f.ssh_strict_host.value = c.ssh_strict_host || 'accept-new';
    if (f.ssh_pass) f.ssh_pass.value = '';
  } else {
    f.engine.value = 'mariadb'; f.port.value = 3306; f.user.value = 'root'; f.env.value = ''; f.tls_mode.value = 'off';
    if (f.group) f.group.value = '';
    if (f.tag) f.tag.value = '';
    if (f.color) f.color.value = '';
    if (f.read_only) f.read_only.checked = false;
    if (f.ssh_enabled) f.ssh_enabled.checked = false;
    if (f.ssh_host) f.ssh_host.value = '';
    if (f.ssh_port) f.ssh_port.value = 22;
    if (f.ssh_user) f.ssh_user.value = '';
    if (f.ssh_auth) f.ssh_auth.value = 'key';
    if (f.ssh_key_path) f.ssh_key_path.value = '';
    if (f.ssh_strict_host) f.ssh_strict_host.value = 'accept-new';
    if (f.ssh_pass) f.ssh_pass.value = '';
  }
  syncColorSwatches(f.color?.value || '');
  syncConnEngineUi(false);
  f.pass.placeholder = c ? tt('conn.pass_keep', null, '(kosong = tidak diubah)') : tt('conn.pass_new', null, 'password database');
  $('conn-form-title').textContent = c ? tt('conn.form_edit', { name: c.name }, `Edit: ${c.name}`) : tt('conn.form_new', null, 'Koneksi Baru');
  $('conn-delete').hidden = $('conn-dup').hidden = $('conn-detail-btn').hidden = !c;
  $('conn-test-result').innerHTML = '';
  $('conn-detail').innerHTML = '';
  renderConnList();
  f.name.focus();
}

$('conn-filter')?.addEventListener('input', renderConnList);
$$('.conn-fpill').forEach((btn) => btn.addEventListener('click', () => {
  connFilterMode = btn.dataset.connFlt || 'all';
  $$('.conn-fpill').forEach((b) => b.classList.toggle('active', b === btn));
  renderConnList();
}));
$('conn-color-swatches')?.addEventListener('click', (e) => {
  const b = e.target.closest('.swatch');
  if (!b) return;
  const val = b.dataset.color || '';
  if ($('conn-form').color) $('conn-form').color.value = val;
  syncColorSwatches(val);
});

$('conn-new-group')?.addEventListener('click', () => createConnGroupDialog().catch(fail));

$('conn-new').onclick = () => editConn(null);
if ($('conn-provision-btn')) {
  $('conn-provision-btn').onclick = () => {
    const cur = formData().engine;
    openProvisionDialog(cur === 'sqlite' ? 'mariadb' : cur);
  };
}

function copyTextWithFeedback(text, btn) {
  if (!navigator.clipboard) return toast(L('Clipboard tidak tersedia di lingkungan ini.', 'Clipboard is unavailable in this environment.'), 'err');
  navigator.clipboard.writeText(text).then(() => {
    if (btn) {
      const old = btn.textContent;
      btn.textContent = tt('common.copied', null, '✓ Tersalin');
      setTimeout(() => { btn.textContent = old; }, 1400);
    }
    toast(L('Konfigurasi disalin ke clipboard.', 'Copied configuration to clipboard.'), 'ok');
  }).catch(() => toast(L('Gagal menyalin ke clipboard.', 'Failed to copy to clipboard.'), 'err'));
}

async function openProvisionDialog(defaultEngine = 'mariadb', opts = {}) {
  const initEng = ['mariadb', 'mysql', 'postgres'].includes(defaultEngine) ? defaultEngine : 'mariadb';
  let currentPlan = null;
  let activeTab = 'compose';
  let activeRuntime = 'docker';
  let activeStorage = 'volume';
  let savedConnId = null;

  const body = `
    <p class="small muted">${tt('prov.desc', null, 'Buat konfigurasi side-by-side atau jalankan container staging lokal.')}</p>
    <div id="prov-form-grid" class="form" style="margin-bottom:10px">
      <div style="margin-bottom:8px">
        <div class="lbl-row" style="margin-bottom:4px;font-size:12px;color:var(--muted)">${esc(tt('prov.runtime', null, 'Jenis Penyediaan'))}</div>
        <div class="seg" id="prov-runtime-seg" style="max-width:460px;margin-bottom:0">
          <button type="button" class="seg-btn active" data-prov-rt="docker">🐳 ${esc(tt('prov.rt_docker', null, 'Docker'))}</button>
          <button type="button" class="seg-btn" data-prov-rt="podman">🦭 ${esc(tt('prov.rt_podman', null, 'Podman'))}</button>
          <button type="button" class="seg-btn" data-prov-rt="native_os">💻 ${esc(tt('prov.rt_native', null, 'Native OS'))}</button>
        </div>
      </div>
      <div class="row3">
        <label><span class="lbl-row">${esc(tt('prov.engine', null, 'Engine Tujuan'))}</span>
          <select id="prov-engine">
            <option value="mariadb">MariaDB</option>
            <option value="mysql">MySQL</option>
            <option value="postgres">PostgreSQL</option>
          </select>
        </label>
        <label><span class="lbl-row">${esc(tt('prov.version', null, 'Versi Target LTS'))} <span class="hint">${esc(tt('prov.version_hint', null, '(kosong = otomatis)'))}</span></span>
          <input id="prov-version" placeholder="${esc(tt('prov.version_ph', null, 'Otomatis LTS terbaik'))}" autocomplete="off">
        </label>
        <label><span class="lbl-row">${esc(tt('prov.port', null, 'Port Host'))} <span class="hint mono">(127.0.0.1)</span></span>
          <input id="prov-port" type="number" min="1024" max="65535" placeholder="${esc(tt('prov.port_ph', null, 'Otomatis'))}">
        </label>
      </div>
      <div class="row2">
        <label><span class="lbl-row">${esc(tt('prov.db', null, 'Nama Database Awal'))}</span>
          <input id="prov-db" value="migrasi_lts" autocomplete="off">
        </label>
        <label id="prov-container-label"><span class="lbl-row">${esc(tt('prov.container', null, 'Nama Container'))} <span class="hint">${tt('prov.container_hint', null, '(wajib <span class="mono">ads-lts-*</span>)')}</span></span>
          <input id="prov-container" placeholder="${esc(tt('prov.container_ph', null, 'Otomatis ads-lts-...'))}" autocomplete="off">
        </label>
      </div>
      <div id="prov-storage-wrap" class="row2">
        <label><span class="lbl-row">${esc(tt('prov.storage_mode', null, 'Penyimpanan Data'))}</span>
          <select id="prov-storage-mode">
            <option value="volume">${esc(tt('prov.st_volume', null, 'Named Volume (Docker/Podman Volume)'))}</option>
            <option value="bind">${esc(tt('prov.st_bind', null, 'Bind Mount (Folder Host / On Mounting)'))}</option>
            <option value="ephemeral">${esc(tt('prov.st_ephemeral', null, 'Sementara (Ephemeral / Tanpa Volume)'))}</option>
          </select>
        </label>
        <label id="prov-vol-label"><span class="lbl-row">${esc(tt('prov.volume_name', null, 'Nama Volume'))} <span class="hint">${esc(tt('prov.version_hint', null, '(kosong = otomatis)'))}</span></span>
          <input id="prov-volume-name" placeholder="${esc(tt('prov.volume_ph', null, 'Otomatis: ads_lts_..._data'))}" autocomplete="off">
        </label>
        <label id="prov-bind-label" hidden><span class="lbl-row">${esc(tt('prov.bind_path', null, 'Path Folder Host (Bind Mount)'))}</span>
          <div class="prov-bind-row">
            <input id="prov-bind-path" class="mono" placeholder="${esc(tt('prov.bind_ph', null, '/path/ke/folder/data'))}" autocomplete="off">
            <button type="button" class="btn small ghost" id="prov-bind-browse">${esc(tt('prov.bind_browse', null, 'Pilih Folder…'))}</button>
          </div>
        </label>
        <div id="prov-eph-note" class="hint" hidden style="align-self:center;padding-bottom:6px">${esc(tt('prov.ephemeral_hint', null, 'Data bersifat sementara dan hilang bila container dihapus.'))}</div>
      </div>
    </div>
    <div class="actions tight" style="margin-bottom:10px">
      <button type="button" class="btn small" id="prov-gen-btn">${esc(tt('prov.refresh_plan', null, '↻ Muat Ulang Rencana'))}</button>
      <span id="prov-meta" class="small muted"></span>
    </div>
    <div class="seg" id="prov-tabs" style="max-width:460px">
      <button type="button" class="seg-btn active" data-prov-tab="compose">docker-compose.yml</button>
      <button type="button" class="seg-btn" data-prov-tab="run">docker run</button>
      <button type="button" class="seg-btn" data-prov-tab="os">${esc(tt('prov.tab_os', null, 'Repo Resmi OS'))}</button>
    </div>
    <div id="prov-pane">…</div>
    <hr style="border:0;border-top:1px solid var(--line);margin:14px 0">
    <div id="prov-container-section">
      <div style="display:flex;justify-content:space-between;align-items:center;gap:8px;flex-wrap:wrap;margin-bottom:8px">
        <b id="prov-rt-title">${esc(tt('prov.docker_title', null, '🐳 Staging Docker Lokal'))}</b>
        <span id="prov-docker-status" class="small muted">${esc(tt('prov.docker_checking', null, 'Memeriksa Docker…'))}</span>
      </div>
      <label class="check" style="margin:6px 0 8px"><input type="checkbox" id="prov-save-conn" checked> ${esc(tt('prov.docker_save', null, 'Otomatis simpan koneksi baru'))}</label>
      <div class="actions tight" style="margin-bottom:8px">
        <button type="button" class="btn primary small" id="prov-docker-start">${esc(tt('prov.docker_start', null, '▶ Jalankan Container LTS Staging'))}</button>
        <button type="button" class="btn small ghost" id="prov-docker-refresh">${esc(tt('prov.docker_refresh', null, '↻ Cek Status Docker'))}</button>
      </div>
      <div id="prov-docker-live" class="hint" hidden style="margin:4px 0 8px"></div>
      <div id="prov-docker-result" class="card inner" hidden style="margin-bottom:10px"></div>
      <div id="prov-containers" class="small"></div>
    </div>
    <div id="prov-native-note" class="card inner small muted" hidden>${tt('prov.native_note', null, 'Mode <b>Native OS</b> memasang layanan database langsung ke sistem operasi menggunakan panduan di atas (tanpa Docker/Podman). Setelah layanan aktif, tambahkan profil koneksinya lewat halaman <b>Koneksi</b>.')}</div>
    <div class="prov-next-bar">
      <div class="prov-next-meta">
        <span class="muted">${esc(tt('upg.next_step', null, 'Langkah upgrade berikutnya:'))}</span>
        <span id="prov-next-target" class="badge ok" hidden></span>
      </div>
      <div class="actions tight">
        <button type="button" class="btn small" id="prov-to-audit">${esc(tt('upg.to_audit_next', null, 'Audit Upgrade Versi →'))}</button>
        <button type="button" class="btn small" id="prov-to-clone">${esc(tt('upg.to_clone_next', null, 'Lanjut ke Clone Database →'))}</button>
      </div>
    </div>
  `;

  await dialog({
    title: tt('prov.title', null, '🚀 Siapkan Server Tujuan LTS (Side-by-Side)'),
    body,
    yes: tt('common.close', null, 'Tutup'),
    hideNo: true,
    wide: true,
    onOpen: () => {
      $('prov-engine').value = initEng;

      const collectSpec = () => ({
        engine: $('prov-engine').value,
        version: $('prov-version').value.trim() || null,
        port: $('prov-port').value ? Number($('prov-port').value) : null,
        db_name: $('prov-db').value.trim() || null,
        container_name: $('prov-container').value.trim() || null,
        runtime: activeRuntime,
        storage_mode: activeStorage,
        volume_name: $('prov-volume-name')?.value.trim() || null,
        bind_path: $('prov-bind-path')?.value.trim() || null,
      });

      const syncStorageUI = () => {
        activeStorage = $('prov-storage-mode')?.value || 'volume';
        if ($('prov-vol-label')) $('prov-vol-label').hidden = activeStorage !== 'volume';
        if ($('prov-bind-label')) $('prov-bind-label').hidden = activeStorage !== 'bind';
        if ($('prov-eph-note')) $('prov-eph-note').hidden = activeStorage !== 'ephemeral';
      };

      const syncRuntimeUI = () => {
        const isCtr = activeRuntime !== 'native_os';
        if ($('prov-container-label')) $('prov-container-label').hidden = !isCtr;
        if ($('prov-storage-wrap')) $('prov-storage-wrap').hidden = !isCtr;
        if ($('prov-container-section')) $('prov-container-section').hidden = !isCtr;
        if ($('prov-native-note')) $('prov-native-note').hidden = isCtr;

        const tabCompose = document.querySelector('[data-prov-tab="compose"]');
        const tabRun = document.querySelector('[data-prov-tab="run"]');
        if (tabCompose) {
          tabCompose.hidden = !isCtr;
          tabCompose.textContent = activeRuntime === 'podman' ? 'compose.yml (Podman)' : 'docker-compose.yml';
        }
        if (tabRun) {
          tabRun.hidden = !isCtr;
          tabRun.textContent = activeRuntime === 'podman' ? 'podman run' : 'docker run';
        }
        if (!isCtr) {
          activeTab = 'os';
        } else if (activeTab === 'os') {
          activeTab = 'compose';
        }
        $$('#prov-tabs .seg-btn').forEach((x) => x.classList.toggle('active', x.dataset.provTab === activeTab));

        const rtTitle = $('prov-rt-title');
        const rtRefresh = $('prov-docker-refresh');
        if (rtTitle) {
          rtTitle.textContent = activeRuntime === 'podman'
            ? tt('prov.podman_title', null, '🦭 Staging Podman Lokal')
            : tt('prov.docker_title', null, '🐳 Staging Docker Lokal');
        }
        if (rtRefresh) {
          rtRefresh.textContent = activeRuntime === 'podman'
            ? tt('prov.podman_refresh', null, '↻ Cek Status Podman')
            : tt('prov.docker_refresh', null, '↻ Cek Status Docker');
        }
        syncStorageUI();
      };

      const renderPane = () => {
        const pane = $('prov-pane');
        if (!pane || !currentPlan) return;
        if (activeTab === 'os') {
          pane.innerHTML = currentPlan.os_guides.map((g, idx) => `
            <div style="margin-bottom:10px">
              <div class="small" style="margin-bottom:4px"><b>${esc(g.os)}</b> <span class="muted">· ${esc(g.package_manager)}</span></div>
              <div class="pre-wrap">
                <pre class="mono" id="prov-os-pre-${idx}">${esc(g.commands)}</pre>
                <button type="button" class="btn small copy" data-prov-copy-idx="${idx}">${esc(tt('common.copy', null, 'Salin'))}</button>
              </div>
            </div>
          `).join('') + (currentPlan.runtime === 'native_os' && currentPlan.notes.length
            ? `<ul class="small muted" style="margin-top:8px">${currentPlan.notes.map((n) => `<li>${esc(n)}</li>`).join('')}</ul>`
            : '');
          pane.querySelectorAll('[data-prov-copy-idx]').forEach((b) => {
            b.onclick = () => copyTextWithFeedback(currentPlan.os_guides[Number(b.dataset.provCopyIdx)].commands, b);
          });
        } else {
          const code = activeTab === 'run' ? (currentPlan.run_cmd || currentPlan.docker_run) : currentPlan.compose_yaml;
          pane.innerHTML = `
            <div class="pre-wrap">
              <pre class="mono" id="prov-code">${esc(code)}</pre>
              <button type="button" class="btn small copy" id="prov-copy-main">${esc(tt('common.copy', null, 'Salin'))}</button>
            </div>
            <ul class="small muted" style="margin-top:8px">${currentPlan.notes.map((n) => `<li>${esc(n)}</li>`).join('')}</ul>
          `;
          $('prov-copy-main').onclick = () => copyTextWithFeedback(code, $('prov-copy-main'));
        }
      };

      const refreshPlan = async () => {
        try {
          const p = await api('provision_plan', { spec: collectSpec() });
          currentPlan = p;
          if (!$('prov-version').value.trim()) $('prov-version').placeholder = L(`Otomatis: ${p.version}`, `Auto: ${p.version}`);
          if (!$('prov-port').value) $('prov-port').placeholder = String(p.port);
          if (!$('prov-container').value.trim()) $('prov-container').placeholder = p.container_name;
          if ($('prov-volume-name') && !$('prov-volume-name').value.trim() && p.storage_mode === 'volume' && p.storage_source) {
            $('prov-volume-name').placeholder = L(`Otomatis: ${p.storage_source}`, `Auto: ${p.storage_source}`);
          }
          if ($('prov-bind-path') && !$('prov-bind-path').value.trim() && p.storage_mode === 'bind' && p.storage_source) {
            $('prov-bind-path').placeholder = p.storage_source;
          }
          const eolTxt = p.eol ? ` · EOL ${esc(p.eol)}` : '';
          const rtBadge = `<span class="badge">${esc(p.runtime_label || 'Docker')}</span>`;
          const stBadge = p.runtime !== 'native_os'
            ? ` · <span class="mono">${esc(p.storage_mode === 'bind' ? 'Bind' : p.storage_mode === 'ephemeral' ? 'Ephemeral' : 'Volume')}</span>`
            : '';
          const imgTxt = p.runtime === 'native_os' ? '' : ` Image <span class="mono">${esc(p.image)}</span> ·`;
          $('prov-meta').innerHTML = `<span class="badge ok">${esc(p.engine_label)} ${esc(p.version)}</span> ${rtBadge}${imgTxt} 127.0.0.1:${p.port}${stBadge}${eolTxt}`;
          renderPane();
        } catch (err) {
          $('prov-meta').innerHTML = `<span class="danger-text">${esc(String(err))}</span>`;
        }
      };

      const refreshDocker = async () => {
        if (activeRuntime === 'native_os') return;
        const stEl = $('prov-docker-status');
        const listEl = $('prov-containers');
        const startBtn = $('prov-docker-start');
        const rtSnap = activeRuntime;
        try {
          const st = await api('provision_docker_status', { runtime: rtSnap });
          if (rtSnap !== activeRuntime) return;
          if (!st.available) {
            stEl.innerHTML = `<span class="badge warn">${esc(tt('prov.unavailable', null, 'Tidak tersedia'))}</span> <span class="muted">${esc(st.error || '')}</span>`;
            startBtn.disabled = true;
            listEl.innerHTML = '';
            return;
          }
          const rtName = st.runtime_label || (rtSnap === 'podman' ? 'Podman' : 'Docker');
          stEl.innerHTML = `<span class="badge ok">${esc(rtName)} v${esc(st.server_version || '?')} ${esc(L('aktif', 'active'))}</span>`;
          startBtn.disabled = false;
          if (!st.containers.length) {
            listEl.innerHTML = `<span class="muted">${tt('prov.none_running', null, 'Belum ada container staging <span class="mono">ads-lts-*</span> yang berjalan.')}</span>`;
          } else {
            listEl.innerHTML = `<div class="table-wrap"><table>
              <thead><tr><th>Container</th><th>Image</th><th>Status</th><th>Port</th><th>${esc(tt('prov.mount_col', null, 'Mount / Volume'))}</th><th></th></tr></thead>
              <tbody>${st.containers.map((c) => `<tr>
                <td class="mono">${esc(c.name)}</td>
                <td class="mono small">${esc(c.image)}</td>
                <td><span class="badge ${c.running ? 'ok' : 'warn'}">${esc(c.status)}</span></td>
                <td class="mono small">${esc(c.ports || '-')}</td>
                <td class="mono small">${esc(c.mounts || '-')}</td>
                <td><button type="button" class="btn small danger ghost" data-prov-stop="${esc(c.name)}">${esc(tt('prov.stop_rm', null, 'Hentikan & Hapus'))}</button></td>
              </tr>`).join('')}</tbody>
            </table></div>`;
            listEl.querySelectorAll('[data-prov-stop]').forEach((b) => {
              b.onclick = () => busy(b, async () => {
                const name = b.dataset.provStop;
                await api('provision_docker_stop', { containerName: name, runtime: activeRuntime });
                toast(tt('prov.stopped_toast', { name }, `Container ${name} dihentikan dan dihapus (volume/folder host tetap aman).`), 'ok');
                await refreshDocker();
              });
            });
          }
        } catch (err) {
          stEl.innerHTML = `<span class="danger-text">${esc(String(err))}</span>`;
        }
      };

      $$('#prov-runtime-seg .seg-btn').forEach((btn) => {
        btn.onclick = () => {
          activeRuntime = btn.dataset.provRt || 'docker';
          $$('#prov-runtime-seg .seg-btn').forEach((x) => x.classList.toggle('active', x === btn));
          syncRuntimeUI();
          refreshPlan();
          refreshDocker();
        };
      });

      $$('#prov-tabs .seg-btn').forEach((btn) => {
        btn.onclick = () => {
          activeTab = btn.dataset.provTab;
          $$('#prov-tabs .seg-btn').forEach((x) => x.classList.toggle('active', x === btn));
          renderPane();
        };
      });

      $('prov-engine').onchange = () => {
        $('prov-version').value = '';
        $('prov-port').value = '';
        $('prov-container').value = '';
        if ($('prov-volume-name')) $('prov-volume-name').value = '';
        refreshPlan();
      };
      $('prov-storage-mode').onchange = () => {
        syncStorageUI();
        refreshPlan();
      };
      $('prov-volume-name')?.addEventListener('change', refreshPlan);
      $('prov-bind-path')?.addEventListener('change', refreshPlan);
      $('prov-bind-browse').onclick = async () => {
        const picked = await nativeFileDialog('open', {
          title: tt('prov.bind_pick_title', null, 'Pilih Folder Host untuk Bind Mount'),
          directory: true,
          multiple: false,
        });
        if (picked && $('prov-bind-path')) {
          $('prov-bind-path').value = picked;
          refreshPlan();
        }
      };
      $('prov-gen-btn').onclick = refreshPlan;
      $$('#prov-form-grid input').forEach((inp) => {
        inp.addEventListener('keydown', (e) => {
          if (e.key === 'Enter') {
            e.preventDefault();
            e.stopPropagation();
            refreshPlan();
          }
        }, true);
      });

      $('prov-docker-refresh').onclick = () => refreshDocker();
      $('prov-docker-start').onclick = () => busy($('prov-docker-start'), async () => {
        if (activeStorage === 'bind' && !$('prov-bind-path').value.trim()) {
          toast(tt('prov.bind_required', null, 'Pilih atau isi path folder host absolut untuk Bind Mount terlebih dahulu.'), 'err');
          $('prov-bind-path').focus();
          return;
        }
        const live = $('prov-docker-live');
        if (live) {
          live.hidden = false;
          live.textContent = activeRuntime === 'podman'
            ? tt('prov.starting_podman', null, 'Menghubungi Podman… (pertama kali bisa mengunduh image ±400–600 MB)')
            : tt('prov.starting', null, 'Menghubungi Docker…');
        }
        const spec = { ...collectSpec(), save_connection: $('prov-save-conn').checked };
        try {
          const res = await api('provision_docker_start', { spec });
          const box = $('prov-docker-result');
          box.hidden = false;
          box.innerHTML = `
            <div style="margin-bottom:6px"><span class="badge ok">READY</span> Container <span class="mono">${esc(res.container_name)}</span> (${esc(res.image)})</div>
            <div class="small mono">Host: ${esc(res.host)} · Port: ${res.port} · User: ${esc(res.user)} · DB: ${esc(res.db_name)}</div>
            <div class="small muted" style="margin-top:4px">${esc(res.storage_summary || '')}</div>
            <div class="small" style="margin-top:4px">Password: <code class="mono">${esc(res.password)}</code></div>
            ${res.saved_connection ? `<div class="hint" style="margin-top:4px">✓ <b>${esc(res.saved_connection.name)}</b> saved.</div>` : ''}
          `;
          toast(`${res.container_name} ready @ 127.0.0.1:${res.port}`, 'ok');
          await refreshDocker();
          if (res.saved_connection) {
            await loadConns();
            savedConnId = res.saved_connection.id;
            const nt = $('prov-next-target');
            if (nt) {
              nt.hidden = false;
              nt.textContent = tt('upg.auto_target', { name: res.saved_connection.name }, `Target otomatis: ${res.saved_connection.name}`);
            }
            const focusBtn = opts.from === 'audit' ? $('prov-to-audit') : $('prov-to-clone');
            if (focusBtn) focusBtn.classList.add('primary');
            if (opts.from === 'audit' && $('audit-tgt') && [...$('audit-tgt').options].some((o) => o.value === savedConnId)) {
              $('audit-tgt').value = savedConnId;
              syncCombo($('audit-tgt'));
            }
            if (opts.from === 'clone' && $('clone-tgt') && [...$('clone-tgt').options].some((o) => o.value === savedConnId)) {
              $('clone-tgt').value = savedConnId;
              syncCombo($('clone-tgt'));
              renderTgtWarn('clone-tgt-warn', savedConnId);
            }
          }
        } finally {
          if (live) live.hidden = true;
        }
      });

      $('prov-to-audit').onclick = () => {
        const tgt = savedConnId || opts.tgtConn || null;
        if (dialogResolve) dialogResolve(true);
        safe(() => openAuditFromUpgrade({ srcConn: opts.srcConn || null, tgtConn: tgt, db: opts.srcDb || null }))();
      };
      $('prov-to-clone').onclick = () => {
        const tgt = savedConnId || opts.tgtConn || null;
        if (dialogResolve) dialogResolve(true);
        safe(() => openCloneFromUpgrade({ srcConn: opts.srcConn || null, tgtConn: tgt, srcDb: opts.srcDb || null }))();
      };

      syncRuntimeUI();
      refreshPlan();
      refreshDocker();
    },
  });
}
$('pass-toggle').onclick = () => { const p = $('conn-form').pass; p.type = p.type === 'password' ? 'text' : 'password'; };
$('conn-dup').onclick = () => {
  const c = conns.find((x) => x.id === editingId);
  editConn(null);
  const f = $('conn-form');
  Object.entries({
    engine: connEngine(c), name: c.name + L(' (salinan)', ' (copy)'), host: c.host, port: c.port || 3306,
    user: c.user || '', default_db: c.default_db || '', role: c.role || 'both', env: c.env || '',
    tls_mode: tlsMode(c), tls_ca: c.tls_ca || '',
    group: c.group || '', tag: c.tag || '', color: c.color || '',
    ssh_host: c.ssh_host || '', ssh_port: c.ssh_port || 22, ssh_user: c.ssh_user || '',
    ssh_auth: c.ssh_auth || 'key', ssh_key_path: c.ssh_key_path || '', ssh_strict_host: c.ssh_strict_host || 'accept-new',
  }).forEach(([k, v]) => { if (f[k]) f[k].value = v; });
  if (f.read_only) f.read_only.checked = Boolean(c.read_only);
  if (f.ssh_enabled) f.ssh_enabled.checked = Boolean(c.ssh_enabled);
  syncColorSwatches(c.color || '');
  syncConnEngineUi(false);
  toast(connEngine(c) === 'sqlite' ? L('Salinan dibuat. Klik Simpan.', 'Duplicate created. Click Save.') : L('Salinan dibuat. Isi password lalu Simpan.', 'Duplicate created. Enter password then Save.'));
};

$('conn-form').addEventListener('submit', (e) => {
  e.preventDefault();
  busy(e.submitter, async () => {
    const data = formData();
    if (data.engine !== 'sqlite' && !data.id && !data.pass && !(await dialog({ title: L('Simpan tanpa password?', 'Save without password?'), body: `<p>${esc(L('Password kosong. Lanjutkan bila akun ini memang tanpa password.', 'Password is blank. Continue if this account has no password.'))}</p>`, yes: tt('common.save', null, 'Simpan') }))) return;
    const saved = await api('save_connection', { conn: data });
    editingId = saved.id;
    await loadConns();
    editConn(saved.id);
    toast(data.engine === 'sqlite' ? L('Koneksi SQLite tersimpan.', 'SQLite connection saved.') : L('Koneksi tersimpan. Password aman di Keychain.', 'Connection saved. Password stored safely in Keychain.'), 'ok');
  });
});

$('conn-test').onclick = (e) => busy(e.currentTarget, async () => {
  const data = formData();
  try {
    const r = await api('test_connection', { conn: data });
    if (data.id) connStatus[data.id] = 'ok';
    const i = r.info;
    const vendor = ENGINE_LABEL[i.engine] || (i.is_mariadb ? 'MariaDB' : 'MySQL');
    const isSq = i.engine === 'sqlite';
    const isPg = i.engine === 'postgres';
    const nsLabel = isPg ? 'Schema' : 'Database';
    $('conn-test-result').innerHTML = `
      <div class="verdict ok" style="margin-top:14px"><div class="big">${esc(L('✓ Terhubung', '✓ Connected'))}</div><div class="detail">${esc(i.version)} · ${r.latency_ms} ${L('md', 'ms')}</div></div>
      ${r.lifecycle ? lifeBanner(r.lifecycle, !!data.id) : ''}
      <div class="stats">
        <div class="stat"><div class="k">${esc(L('Versi', 'Version'))}</div><div class="v">${i.major}.${i.minor}.${i.patch}</div></div>
        <div class="stat"><div class="k">Engine</div><div class="v">${esc(vendor)}</div></div>
        <div class="stat"><div class="k">${nsLabel}</div><div class="v">${r.databases.length}</div></div>
        <div class="stat"><div class="k">Charset</div><div class="v small">${esc(i.charset)}</div><div class="small muted">${esc(i.collation)}</div></div>
      </div>
      ${isSq ? `<div class="small"><b>File:</b> <span class="mono">${esc(data.host)}</span></div>` : `
      <div class="small"><b>${esc(L('Enkripsi:', 'Encryption:'))}</b> ${r.tls_version ? `<span class="badge ${r.tls_mode === 'insecure' ? 'warn' : 'ok'}">🔒 ${esc(r.tls_version)}</span> <span class="mono">${esc(r.tls_cipher)}</span>${r.tls_mode === 'insecure' ? ` <span class="danger-text">${esc(L('— sertifikat TIDAK diverifikasi', '— certificate NOT verified'))}</span>` : esc(L(' — sertifikat terverifikasi', ' — certificate verified'))}` : `<span class="badge warn">${esc(L('⚠ TIDAK TERENKRIPSI', '⚠ UNENCRYPTED'))}</span>`}</div>
      <div class="small"><b>${esc(L('Login sebagai:', 'Logged in as:'))}</b> <span class="mono">${esc(i.current_user)}</span></div>`}
      ${i.sql_mode ? `<div class="small"><b>sql_mode:</b> <span class="mono">${esc(i.sql_mode)}</span></div>` : (isMysqlFamily({ engine: i.engine }) ? `<div class="small"><b>sql_mode:</b> <span class="mono">${esc(L('(kosong — non-strict)', '(empty — non-strict)'))}</span></div>` : '')}
      ${r.pg_databases?.length ? `<div class="small"><b>${esc(L('Database di server:', 'Server databases:'))}</b> <span class="mono">${esc(r.pg_databases.join(', '))}</span></div>` : ''}
      ${r.grants?.length ? `<h3>${esc(L('Hak akses', 'Privileges / Grants'))}</h3><pre>${esc(r.grants.join('\n'))}</pre>` : ''}
      ${data.id ? '' : `<p class="hint" style="margin-top:8px">${L('Koneksi berhasil — jangan lupa klik <b>Simpan</b>.', 'Connection succeeded — remember to click <b>Save</b>.')}</p>`}`;
  } catch (err) {
    if (data.id) connStatus[data.id] = 'err';
    $('conn-test-result').innerHTML = `<div class="verdict err" style="margin-top:14px"><div class="big">${esc(L('✕ Gagal terhubung', '✕ Connection failed'))}</div><div class="detail">${esc(err)}</div></div>
      <p class="small"><a data-goto-help="masalah">${esc(L('Lihat pemecahan masalah →', 'View troubleshooting →'))}</a></p>`;
  }
  renderConnList();
});

/* ------------------------------------------------------------- Detail server & rekomendasi upgrade */
const lifeLabels = () => ({
  kritis: ['err', L('⛔ KRITIS — harus segera di-upgrade', '⛔ CRITICAL — immediate upgrade needed')],
  segera: ['warn', L('⚠ Segera jadwalkan upgrade', '⚠ Schedule upgrade soon')],
  disarankan: ['info', L('ℹ Upgrade disarankan (tidak mendesak)', 'ℹ Upgrade recommended (non-urgent)')],
  terbaru: ['ok', L('✓ Versi direkomendasikan', '✓ Recommended version')],
  tidak_dikenal: ['info', L('? Versi tidak ada di data siklus hidup', '? Version missing from lifecycle catalog')],
});
function lifeBanner(l, canDetail = false) {
  const map = lifeLabels();
  const [cls, label] = map[l.status] || map.tidak_dikenal;
  const vcls = cls === 'info' ? 'warn' : cls;
  return `
    <div class="life ${cls}">
      <div class="life-head">
        <span class="badge ${cls}">${esc(label)}</span>
        <span class="life-series">${esc(l.vendor)} ${esc(l.series)}${l.lts ? ' <span class="badge acc">LTS</span>' : ''}</span>
        <span class="spacer"></span>
        <span class="small muted" title="${esc(L('0 = aman, 100 = harus segera', '0 = safe, 100 = urgent'))}">${esc(L('Urgensi upgrade', 'Upgrade urgency'))} <b>${l.urgency}</b>/100</span>
      </div>
      <div class="meter ${vcls}" role="meter" aria-valuemin="0" aria-valuemax="100" aria-valuenow="${l.urgency}"><i style="width:${l.urgency}%"></i></div>
      <div class="life-title">${esc(l.headline)}</div>
      <ul class="small">${l.reasons.map((x) => `<li>${esc(x)}</li>`).join('')}</ul>
      <div class="small muted">${esc(L('Dukungan berakhir:', 'End of support:'))} <b>${esc(l.eol || L('mengikuti rilis berikutnya (jangka pendek)', 'tracks next release (short-term)'))}</b>${l.days_left != null ? ` (${l.days_left < 0 ? fmt(-l.days_left) + L(' hari lalu', ' days ago') : fmt(l.days_left) + L(' hari lagi', ' days left')})` : ''}
        · ${esc(L('Rekomendasi:', 'Recommended:'))} <b>${esc(l.vendor)} ${esc(l.recommended)} LTS</b> (${esc(L('sampai', 'until'))} ${esc(l.recommended_eol)}) · ${esc(L('data per', 'as of'))} ${esc(l.data_as_of)}
        ${canDetail ? ` · <a data-act="conn-detail">${esc(L('Lihat detail server →', 'View server details →'))}</a>` : ''}</div>
    </div>`;
}
const uptime = (s) => { const d = Math.floor(s / 86400), h = Math.floor((s % 86400) / 3600); return d ? L(`${d} hari ${h} jam`, `${d}d ${h}h`) : L(`${h} jam ${Math.floor((s % 3600) / 60)} mnt`, `${h}h ${Math.floor((s % 3600) / 60)}m`); };

function renderServerDetail(d, target) {
  const v = d.variables || {};
  const row = (k, val) => `<tr><td class="muted">${esc(k)}</td><td class="mono">${esc(val ?? '-')}</td></tr>`;
  const eng = d.info?.engine || (d.info?.is_mariadb ? 'mariadb' : 'mysql');
  const isMysql = eng === 'mariadb' || eng === 'mysql';
  const isPg = eng === 'postgres';
  const isSq = eng === 'sqlite';
  target.innerHTML = `
    <div class="card inner">
      <h2>${esc(L('Detail server', 'Server details'))} ${engineBadge({ engine: eng })}</h2>
      ${d.lifecycle ? lifeBanner(d.lifecycle) : ''}
      <div class="stats">
        <div class="stat"><div class="k">${esc(L('Versi', 'Version'))}</div><div class="v">${esc(d.info.major + '.' + d.info.minor + '.' + d.info.patch)}</div><div class="small muted">${esc(d.info.version)}</div></div>
        ${isSq ? '' : `<div class="stat"><div class="k">${esc(L('Aktif sejak', 'Uptime'))}</div><div class="v small">${uptime(d.uptime_s)}</div><div class="small muted">${fmt(d.threads_connected)} ${esc(L('koneksi aktif', 'active threads'))}</div></div>`}
        <div class="stat"><div class="k">${isPg ? 'Schema' : 'Database'}</div><div class="v">${fmt(d.databases.length)}</div></div>
        <div class="stat"><div class="k">${esc(L('Tabel', 'Tables'))}</div><div class="v">${fmt(d.total_tables)}</div></div>
        <div class="stat"><div class="k">${esc(L('Ukuran data', 'Data size'))}</div><div class="v">${bytes(d.total_size)}</div></div>
      </div>
      <div class="small"><b>Engine:</b> ${d.engines.map(([e, n]) => `<span class="badge ${['InnoDB', 'PostgreSQL', 'SQLite'].includes(e) ? 'ok' : 'warn'}">${esc(e || '?')} ${fmt(n)}</span>`).join(' ') || '-'}</div>
      <h3>${esc(L('Temuan', 'Findings'))}</h3>
      ${issuesView(d.findings)}
      ${d.upgrade_steps?.length ? `<h3>${esc(L('Langkah upgrade (dilakukan mandiri)', 'Upgrade steps (manual)'))}</h3>
      <p class="hint">${L('Aplikasi ini tidak mengganti versi server — itu dilakukan admin di mesin server.', 'TautDB does not upgrade the server binary in-place — an admin handles that on the server.')}${isMysql ? L(' Aplikasi membantu <b>audit</b>, <b>memindahkan data tanpa rusak</b> ke server versi baru, dan <b>membuktikan hasilnya identik</b>.', ' TautDB helps you <b>audit</b>, <b>migrate rows safely</b> to the new server, and <b>prove the checksums match</b>.') : ''}</p>
      <ol class="small steps-list">${d.upgrade_steps.map((x) => `<li>${esc(x)}</li>`).join('')}</ol>` : ''}
      ${!isSq ? `<div class="actions tight" style="margin-top:8px">
        <button class="btn small primary" type="button" data-provision-engine="${esc(eng)}">${esc(tt('conn.provision_btn', null, '🚀 Siapkan Server Tujuan LTS…'))}</button>
        ${isMysql || isPg ? `<button class="btn small" data-view-link="audit">${esc(tt('upg.to_audit_next', null, 'Audit Upgrade →'))}</button><button class="btn small" data-view-link="clone">${esc(tt('upg.to_clone', null, 'Clone Database →'))}</button>` : ''}
      </div>` : ''}
      <h3>${isPg ? 'Schema' : 'Database'}</h3>
      <div class="table-wrap" style="max-height:320px"><table>
        <thead><tr><th>${isPg ? 'Schema' : 'Database'}</th><th>Charset</th><th>${esc(L('Tabel', 'Tables'))}</th>${isMysql ? '<th>Non-InnoDB</th>' : ''}<th>${esc(L('~Baris', '~Rows'))}</th><th>${esc(L('Ukuran', 'Size'))}</th><th>${esc(L('View', 'Views'))}</th>${isMysql ? `<th>${esc(L('Routine', 'Routines'))}</th><th>${esc(L('Trigger', 'Triggers'))}</th><th>${esc(L('Event', 'Events'))}</th>` : ''}</tr></thead>
        <tbody>${d.databases.map((x) => `<tr>
          <td class="mono">${esc(x.name)}</td><td class="small">${esc(x.charset)}</td><td class="num">${fmt(x.tables)}</td>
          ${isMysql ? `<td class="num">${x.non_innodb ? `<span class="badge warn">${fmt(x.non_innodb)}</span>` : '0'}</td>` : ''}
          <td class="num">${fmt(x.rows_estimate)}</td><td class="num">${bytes(x.size_bytes)}</td>
          <td class="num">${fmt(x.views)}</td>${isMysql ? `<td class="num">${fmt(x.routines)}</td><td class="num">${fmt(x.triggers)}</td><td class="num">${fmt(x.events)}</td>` : ''}</tr>`).join('') || `<tr><td colspan="10" class="muted">${esc(L('Tidak ada database.', 'No databases.'))}</td></tr>`}</tbody>
      </table></div>
      <h3>${isSq ? L('Pragma & file', 'Pragmas & file') : L('Variabel server', 'Server variables')}</h3>
      <div class="table-wrap" style="max-height:260px"><table><tbody>
        ${isMysql ? row('sql_mode', d.info.sql_mode || L('(kosong — non-strict)', '(empty — non-strict)')) : ''}
        ${row('charset / collation', d.info.charset + ' / ' + d.info.collation)}
        ${Object.entries(v).map(([k, val]) => row(k, k.endsWith('_size') || k === 'max_allowed_packet' ? `${val} (${bytes(val)})` : val)).join('')}
      </tbody></table></div>
    </div>`;
  target.querySelectorAll('[data-provision-engine]').forEach((btn) => {
    btn.onclick = () => openProvisionDialog(btn.dataset.provisionEngine);
  });
}

async function showServerDetail(btn) {
  const id = editingId;
  if (!id) return;
  await busy(btn, async () => {
    $('conn-detail').innerHTML = `<div class="card muted" style="margin-top:12px">${esc(L('Membaca detail server…', 'Loading server details…'))}</div>`;
    try {
      const d = await api('server_detail', { connId: id });
      connStatus[id] = 'ok';
      renderServerDetail(d, $('conn-detail'));
    } catch (err) {
      connStatus[id] = 'err';
      $('conn-detail').innerHTML = '';
      throw err;
    } finally { renderConnList(); }
  });
}
$('conn-detail-btn').onclick = (e) => showServerDetail(e.currentTarget);
$('conn-test-result').addEventListener('click', (e) => {
  if (e.target.closest('[data-act="conn-detail"]')) { e.preventDefault(); showServerDetail($('conn-detail-btn')); }
});

$('conn-delete').onclick = async () => {
  const c = conns.find((x) => x.id === editingId);
  if (!c) return;
  if (!(await dialog({ title: L('Hapus koneksi?', 'Delete connection?'), body: `<p>${L(`Profil <b>${esc(c.name)}</b> dan passwordnya di Keychain akan dihapus. <b>Database di server tidak terpengaruh.</b>`, `Profile <b>${esc(c.name)}</b> and its Keychain password will be deleted. <b>The database server itself is untouched.</b>`)}</p>`, yes: tt('common.delete', null, 'Hapus'), danger: true }))) return;
  await api('delete_connection', { id: c.id }).catch(fail);
  editingId = null;
  await loadConns();
  editConn(null);
};

/* ------------------------------------------------------------- Cache daftar DB & tabel */
const cache = { dbs: {}, tables: {}, cols: {} };
async function getDbs(connId, force = false) {
  if (!connId) return [];
  if (force || !cache.dbs[connId]) cache.dbs[connId] = await api('list_databases', { connId });
  return cache.dbs[connId];
}
async function getTables(connId, dbName, force = false) {
  if (!connId || !dbName) return [];
  const k = connId + '|' + dbName;
  // Daftar view/fungsi/prosedur dipertahankan: explorer merendernya langsung dari cache dan tidak memuat ulang sendiri.
  if (force) sqlCacheDrop(connId, dbName, { keepObjs: true });
  if (force || !cache.tables[k]) cache.tables[k] = await api('list_tables', { connId, dbName });
  return cache.tables[k];
}
const dropTableCache = (connId, dbName) => { delete cache.tables[connId + '|' + dbName]; };

async function fillDbSelect(connSel, dbSel) {
  if (!connSel.value) { setOptions(dbSel, ''); return; }
  dbSel.disabled = true;
  try {
    const dbs = await getDbs(connSel.value);
    const c = conns.find((x) => x.id === connSel.value);
    setOptions(dbSel, '<option value="">Pilih database…</option>' + dbs.map((d) => `<option>${esc(d)}</option>`).join(''), c?.default_db);
  } finally { dbSel.disabled = false; syncCombo(dbSel); }
}
async function fillTableSelect(connSel, dbSel, tblSel, { includeViews = false } = {}) {
  if (!connSel.value || !dbSel.value) { setOptions(tblSel, ''); return []; }
  tblSel.disabled = true;
  try {
    const base = (await getTables(connSel.value, dbSel.value))
      .filter((t) => t.table_type === 'BASE TABLE' || (includeViews && t.table_type === 'VIEW'));
    const ph = includeViews ? `Pilih tabel / view (${fmt(base.length)})…` : `Pilih tabel (${fmt(base.length)})…`;
    setOptions(tblSel, `<option value="">${ph}</option>` + base.map((t) =>
      `<option value="${esc(t.name)}">${esc(t.name)}  ·  ${t.table_type === 'VIEW' ? 'VIEW' : `${esc(t.engine)} · ~${fmt(t.rows_estimate)} baris`}</option>`).join(''));
    return base;
  } finally { tblSel.disabled = false; syncCombo(tblSel); }
}

/* ------------------------------------------------------------- Segarkan database & tabel per koneksi */
/* Cache di atas bertahan selama aplikasi terbuka; tabel yang dibuat di luar aplikasi (mis. migrasi Laravel)
   baru terlihat setelah koneksinya disegarkan. Backend selalu membaca information_schema langsung. */

/** Selisih dua daftar nama (urutan tidak berpengaruh). */
function diffNames(before, after) {
  const b = new Set(before || []), a = new Set(after || []);
  return { added: [...a].filter((x) => !b.has(x)).sort(), removed: [...b].filter((x) => !a.has(x)).sort() };
}

/** Halaman yang menampilkan database/tabel suatu koneksi mendaftarkan penyegar di sini. */
const refreshHooks = [];
const onConnRefresh = (fn) => refreshHooks.push(fn);
const refreshing = new Set();

/** Pilih kembali nilai lama pada <select> bila masih ada (setOptions bisa memilih default koneksi). */
function keepSelected(sel, value) {
  if (value && [...sel.options].some((o) => o.value === value) && sel.value !== value) { sel.value = value; syncCombo(sel); }
}

/**
 * Muat ulang daftar database (dan tabel database yang pernah dibuka) satu koneksi, laporkan perubahannya,
 * lalu segarkan semua halaman yang memakai koneksi itu. `dbName` = hanya satu database.
 */
async function refreshConn(connId, { dbName = null } = {}) {
  if (!connId) throw 'Pilih koneksi dulu.';
  if (refreshing.has(connId)) return;
  refreshing.add(connId);
  try {
    const name = conns.find((x) => x.id === connId)?.name || connId;
    // Ambil daftar baru dulu: bila server tidak terjangkau, cache lama tetap dipakai.
    const freshDbs = await api('list_databases', { connId });
    const oldDbs = cache.dbs[connId];
    const pre = connId + '|';
    const oldTables = {};
    for (const [k, v] of Object.entries(cache.tables)) {
      if (!k.startsWith(pre) || !Array.isArray(v)) continue;
      const db = k.slice(pre.length);
      if (!dbName || db === dbName) oldTables[db] = v.map((t) => t.name);
    }
    sqlCacheDrop(connId, dbName);
    cache.dbs[connId] = freshDbs;
    const added = [], removed = [], goneDbs = [];
    let tableCount = 0;
    const scope = dbName ? [dbName] : Object.keys(oldTables);
    for (const db of scope) {
      if (!freshDbs.includes(db)) { if (oldTables[db]) goneDbs.push(db); continue; }
      const now = (await getTables(connId, db, true)).map((t) => t.name);
      tableCount += now.length;
      if (!oldTables[db]) continue;
      const d = diffNames(oldTables[db], now);
      added.push(...d.added.map((t) => `${db}.${t}`));
      removed.push(...d.removed.map((t) => `${db}.${t}`));
    }
    const dbDiff = !dbName && oldDbs ? diffNames(oldDbs, freshDbs) : { added: [], removed: [] };
    for (const fn of refreshHooks) {
      try { await fn(connId, dbName); } catch (e) { console.warn('penyegar halaman gagal', e); }
    }
    const list = (xs) => xs.slice(0, 5).join(', ') + (xs.length > 5 ? `, … (+${fmt(xs.length - 5)})` : '');
    const parts = [];
    if (added.length) parts.push(`+${fmt(added.length)} ${L('tabel baru', 'new table(s)')} (${list(added)})`);
    if (removed.length) parts.push(`${fmt(removed.length)} ${L('tabel hilang', 'removed table(s)')} (${list(removed)})`);
    if (dbDiff.added.length) parts.push(`+${fmt(dbDiff.added.length)} ${L('database baru', 'new database(s)')} (${list(dbDiff.added)})`);
    if (dbDiff.removed.length || goneDbs.length) parts.push(`${L('database hilang:', 'removed database(s):')} ${list([...new Set([...dbDiff.removed, ...goneDbs])])}`);
    const what = dbName ? `database ${dbName} (${fmt(tableCount)} ${L('tabel', 'tables')})` : `${fmt(freshDbs.length)} database`;
    toast(parts.length ? L(`${name} disegarkan: ${parts.join(' · ')}.`, `${name} refreshed: ${parts.join(' · ')}.`) : L(`${name} disegarkan: tidak ada perubahan (${what}).`, `${name} refreshed: no changes (${what}).`), parts.length ? 'ok' : 'info');
    return { added, removed, dbs: dbDiff };
  } finally {
    refreshing.delete(connId);
  }
}

/* ------------------------------------------------------------- Beranda */
async function renderHome() {
  let reports = [];
  try { reports = await api('list_reports'); } catch { /* abaikan */ }
  const has = (k) => reports.some((r) => r.file.startsWith(k + '_'));
  const steps = [
    ['conn', tt('home.step_conn_t', null, 'Koneksi'), tt('home.step_conn_d', { n: conns.length }, `${conns.length} koneksi tersimpan`), conns.length >= 2],
    ['audit', tt('home.step_audit_t', null, 'Audit Upgrade'), tt('home.step_audit_d', null, 'Cek kesiapan server lama'), has('audit')],
    ['clone', tt('home.step_clone_t', null, 'Clone / Designer'), tt('home.step_clone_d', null, 'Pindahkan tabel atau rancang struktur baru'), has('clone')],
    ['transfer', tt('home.step_transfer_t', null, 'Transfer Kustom'), tt('home.step_transfer_d', null, 'Petakan kolom lama → baru'), has('transfer')],
    ['reports', tt('home.step_reports_t', null, 'Laporan'), tt('home.step_reports_d', { n: reports.length }, `${reports.length} laporan tersimpan`), reports.length > 0],
  ];
  $('home-steps').innerHTML = steps.map(([v, t, d, done], i) => `
    <div class="step ${done ? 'done' : ''}" data-view-link="${v}" tabindex="0">
      <div class="n">${done ? '✓' : i + 1}</div><div class="t">${esc(t)}</div><div class="d">${esc(d)}</div>
      <a class="small">${esc(tt('common.open', null, 'Buka →'))}</a>
    </div>`).join('');
  $('home-conns').innerHTML = conns.length ? `<div class="item-list">${conns.map((c) => {
    const cc = connColorClass(c);
    const badges = [engineBadge(c), envBadge(c.env), connTagBadge(c), roBadge(c), sshBadge(c), roleBadge(c.role)].filter(Boolean).join('');
    const sub = `${c.group ? `[${c.group}] · ` : ''}${connEngine(c) === 'sqlite' ? c.host : `${c.host}:${c.port}`}`;
    return `<div class="item conn-item ${cc} ${cc ? 'has-color' : ''}">${cc ? '<span class="conn-rail" aria-hidden="true"></span>' : ''}<span class="dot ${connStatus[c.id] || ''}"></span>
      <div class="grow"><div class="conn-name">${esc(c.name)}</div><div class="conn-badges">${badges}</div><div class="s">${esc(sub)}</div></div>
      <button class="btn small" data-test="${esc(c.id)}">${esc(tt('common.test', null, 'Tes'))}</button></div>`;
  }).join('')}</div>`
    : `<div class="empty">${esc(tt('home.no_conn', null, 'Belum ada koneksi.'))} <a data-view-link="conn">${esc(tt('home.add_now', null, 'Tambah sekarang →'))}</a></div>`;
  $$('[data-test]', $('home-conns')).forEach((b) => b.onclick = (e) => busy(e.currentTarget, async () => {
    const c = conns.find((x) => x.id === b.dataset.test);
    try { const r = await api('test_connection', { conn: c }); connStatus[c.id] = 'ok'; toast(`${c.name}: OK (${r.info.version}, ${r.latency_ms} ms)`, 'ok'); }
    catch (err) { connStatus[c.id] = 'err'; fail(`${c.name}: ${err}`); }
    renderHome();
  }));
  $('home-reports').innerHTML = reports.length ? `<div class="item-list">${reports.slice(0, 6).map((r) => `
    <div class="item" data-open-report="${esc(r.file)}"><div class="grow"><div class="t">${reportKind(r.file)} ${esc(reportName(r.file))}</div><div class="s">${esc(r.modified)}</div></div></div>`).join('')}</div>`
    : `<div class="empty">${esc(tt('home.no_reports', null, 'Belum ada laporan.'))}</div>`;
  $$('[data-open-report]', $('home-reports')).forEach((el) => el.onclick = () => { go('reports').then(() => openReport(el.dataset.openReport)); });
}

/* ------------------------------------------------------------- Temuan (issues) */
let issuesSeq = 0;
/* Penjelasan singkat per kategori temuan untuk panel "Perbaiki" (Transfer Kustom). */
const issueHelpMap = () => isEn() ? {
  lookup: 'Source value was not found (or matched multiple rows) in the Lookup reference table. Either clean up the source data / add the missing reference row, skip those rows (and export them to CSV), or pick "Set NULL" in Lookup options if the target column allows NULL.',
  'ganti-nilai': 'A source value has no pair in the Value Map list. Add the value and map a target, choose Set NULL, keep as-is, or skip matching rows.',
  panjang: 'Value exceeds the target column length and will be rejected in strict mode. Clean the text (e.g. "Strip non-digits" for formatted IDs), pick "Truncate to column length" if trimming is safe, Set NULL, or skip those rows.',
  null: 'Mapped result is NULL for a NOT NULL target column. Provide a default replacement, fall back to another column, write a custom SQL expression (e.g. COALESCE), fix source data, allow NULL in DB Designer, or skip null rows.',
  tanggal: '0000-00-00 dates are rejected by newer servers (strict mode). Convert to NULL (if nullable), supply a valid fallback date (e.g. 1970-01-01), fall back to another date column, write a SQL expression, or skip those rows.',
  angka: 'Non-numeric text found for a numeric target column. Use boolean conversion (Y/N, true/false → 1/0) for tinyint(1)/bit(1), "Strip non-digits" for numbers with symbols, write a custom CASE WHEN expression, or skip those rows.',
  'kolom-terisi': 'Rows have more than one candidate source column populated. Pick which column takes precedence in the conflicts table below, use first in order, or skip conflicting rows.',
  wajib: 'A required NOT NULL target column without a default value is still unmapped. Choose a source column, constant, SQL expression, or Lookup for it.',
  lewati: 'These rows will be skipped (source database is untouched). Export the skipped list to CSV to review and fix later, or disable row-skipping for this column.',
  tipe: 'Source and target data types differ. Check sample rows carefully — strict mode rejects unconvertible values.',
  engine: 'Non-InnoDB source table cannot provide a transactional snapshot. Pause writes on the source table during transfer or ensure target uses InnoDB.',
  kunci: 'UPSERT requires a PRIMARY or UNIQUE key on the target table so matching rows are updated rather than inserted.',
  join: 'LEFT JOIN can duplicate rows if one primary row matches multiple joined rows (fan-out). Ensure join keys are unique or use a VIEW with GROUP BY.',
} : {
  lookup: 'Nilai di tabel asal tidak ditemukan (atau cocok ke lebih dari satu baris) di tabel acuan Lookup. Pilihan: perbaiki nilainya di database asal atau tambahkan barisnya ke tabel acuan; lewati baris itu (tidak dimigrasikan, daftarnya bisa disimpan sebagai CSV); atau, bila kolom tujuan boleh NULL, pilih "Isi NULL" di opsi Lookup. Nilai yang cocok ke lebih dari satu baris harus dibuat jelas dulu: pakai pencocokan persis atau rapikan tabel acuan.',
  'ganti-nilai': 'Ada nilai di kolom asal yang belum punya pasangan di daftar Ganti nilai. Tambahkan nilainya ke daftar lalu isi nilai tujuannya, isi NULL, biarkan apa adanya, atau lewati barisnya.',
  panjang: 'Nilai lebih panjang dari kapasitas kolom tujuan dan akan ditolak server (tidak pernah dipotong diam-diam). Rapikan isinya (mis. "Hapus selain angka" untuk NIK yang berisi titik/spasi), pilih "Potong sesuai panjang kolom" bila memang boleh dipotong menjadi N karakter, isi NULL bila kolom boleh kosong, atau lewati barisnya. Jangan sekadar memperbesar kolom tujuan bila datanya memang salah.',
  null: 'Hasil pemetaan bernilai NULL padahal kolom tujuan NOT NULL. Isi nilai pengganti (default), ambil fallback dari kolom sumber lain, tulis ekspresi SQL kustom (mis. COALESCE), lengkapi datanya di database asal, ubah kolom tujuan menjadi boleh NULL di DB Designer, atau lewati baris yang kosong.',
  tanggal: 'Tanggal 0000-00-00 ditolak MariaDB versi baru (strict mode). Ubah menjadi NULL (bila kolom tujuan boleh NULL), isi tanggal pengganti yang valid (mis. 1970-01-01), ambil fallback dari kolom sumber lain (mis. COALESCE(NULLIF(tg2, \'0000-00-00\'), tgl)), tulis ekspresi SQL kustom, atau lewati barisnya.',
  angka: 'Ada nilai teks yang bukan angka untuk kolom angka. Gunakan konversi boolean teks (Y/N, Ya/Tidak, true/false → 1/0) untuk kolom tinyint(1)/bit(1), "Hapus selain angka" bila isinya angka bercampur simbol, tulis ekspresi SQL kustom (mis. CASE WHEN …), atau lewati barisnya.',
  'kolom-terisi': 'Ada baris yang lebih dari satu kolom asalnya terisi. Pilih kolom yang diakui di tabel "Baris dengan lebih dari satu kolom terisi", pakai kolom pertama pada urutan, atau lewati barisnya.',
  wajib: 'Kolom tujuan NOT NULL tanpa nilai default belum dipetakan. Pilih sumbernya (kolom, nilai tetap, Ekspresi SQL, Lookup, dll.) di baris kolom tersebut.',
  lewati: 'Baris-baris ini tidak akan dimigrasikan; database asal tidak berubah. Simpan daftarnya (CSV) untuk diperbaiki lalu dimigrasikan ulang, atau batalkan opsi lewati untuk kolom ini.',
  tipe: 'Tipe data asal dan tujuan berbeda. Periksa contoh hasil; server menolak nilai yang tidak bisa dikonversi (strict mode).',
  engine: 'Tabel non-InnoDB tidak punya snapshot konsisten/transaksi. Hentikan penulisan ke tabel asal selama transfer, atau ubah engine tujuan ke InnoDB di DB Designer.',
  kunci: 'UPSERT butuh PRIMARY/UNIQUE key di tabel tujuan agar baris yang sama diperbarui, bukan ditambah.',
  join: 'LEFT JOIN menggandakan baris jika satu baris di tabel utama cocok ke lebih dari satu baris di tabel join (fan-out). Periksa keunikan kunci ON pada tabel join, atau pakai VIEW dengan GROUP BY sebagai sumber.',
};

function issuesView(issues, { onFix = null, onGoto = null } = {}) {
  const id = 'iss' + (++issuesSeq);
  const counts = { error: 0, warn: 0, info: 0 };
  issues.forEach((i) => counts[i.level]++);
  const labels = { error: 'ERROR', warn: L('PERINGATAN', 'WARNING'), info: 'INFO' };
  const helpMap = issueHelpMap();
  setTimeout(() => {
    $$(`.filters[data-for="${id}"] .btn`).forEach((b) => b.onclick = () => {
      b.parentElement.querySelectorAll('.btn').forEach((x) => x.classList.toggle('on', x === b));
      $$(`#${id} .issue-wrap`).forEach((el) => el.hidden = b.dataset.f !== 'all' && el.dataset.l !== b.dataset.f);
    });
    if (!onFix) return;
    $$(`#${id} .fix-toggle`).forEach((b) => b.onclick = () => {
      const panel = b.closest('.issue-wrap').querySelector('.fix-panel');
      panel.hidden = !panel.hidden;
      b.textContent = panel.hidden ? L('Perbaiki ▾', 'Fix ▾') : L('Perbaiki ▴', 'Fix ▴');
    });
    $$(`#${id} [data-fix]`).forEach((b) => b.onclick = () => onFix(issues[Number(b.dataset.n)], b.dataset.fix, b));
    $$(`#${id} [data-goto]`).forEach((b) => b.onclick = () => onGoto?.(b.dataset.goto));
  });
  if (!issues.length) return `<div class="muted small">${esc(L('Tidak ada temuan.', 'No issues found.'))}</div>`;
  return `
    <div class="filters" data-for="${id}">
      <button class="btn small on" data-f="all">${esc(L(`Semua (${issues.length})`, `All (${issues.length})`))}</button>
      ${counts.error ? `<button class="btn small" data-f="error">Error (${counts.error})</button>` : ''}
      ${counts.warn ? `<button class="btn small" data-f="warn">${esc(L(`Peringatan (${counts.warn})`, `Warnings (${counts.warn})`))}</button>` : ''}
      ${counts.info ? `<button class="btn small" data-f="info">Info (${counts.info})</button>` : ''}
    </div>
    <div class="issues" id="${id}">${issues.map((i, n) => {
      const extra = i.category === 'lewati' ? [{ id: 'export_skipped', label: L('Simpan daftar baris (CSV)…', 'Export skipped rows (CSV)…') }, { id: 'skip_off', label: L('Batalkan lewati baris', 'Disable row skipping') }] : [];
      const fixes = [...(i.fixes || []), ...extra];
      const help = helpMap[i.category];
      const fixable = onFix && i.level !== 'info' && (fixes.length || help || i.target);
      return `<div class="issue-wrap" data-l="${i.level}">
      <div class="issue ${i.level}" data-l="${i.level}">
        <span class="badge ${i.level}">${labels[i.level]}</span>
        <span class="cat">${esc(i.category)}</span>
        <span><span class="obj">${esc(i.object)}</span> — ${esc(i.message)}</span>
        ${fixable ? `<button class="btn small ghost fix-toggle" type="button">${esc(L('Perbaiki ▾', 'Fix ▾'))}</button>` : ''}
      </div>
      ${fixable ? `<div class="fix-panel" hidden>
        ${help ? `<p class="hint"><b>${esc(L('Apa artinya:', 'What this means:'))}</b> ${esc(help)}</p>` : ''}
        <div class="actions tight">
          ${fixes.map((f) => `<button class="btn small ${f.id === 'skip_rows' ? 'danger ghost' : ''}" type="button" data-fix="${esc(f.id)}" data-n="${n}">${esc(f.label)}</button>`).join('')}
          ${i.target ? `<button class="btn small ghost" type="button" data-goto="${esc(i.target)}">${esc(L('Ke kolom ini', 'Go to column'))}</button>` : ''}
        </div></div>` : ''}
      </div>`;
    }).join('')}</div>`;
}

/* ------------------------------------------------------------- Upgrade workflow shortcuts */
function upgradeEngineForConn(connId) {
  const c = conns.find((x) => x.id === connId);
  const eng = connEngine(c);
  return ['mariadb', 'mysql', 'postgres'].includes(eng) ? eng : 'mariadb';
}

async function openAuditFromUpgrade({ srcConn, tgtConn, db } = {}) {
  await go('audit');
  const hasOpt = (sel, val) => !!val && [...sel.options].some((o) => o.value === val);
  const srcEl = $('audit-src');
  const tgtEl = $('audit-tgt');
  if (hasOpt(srcEl, srcConn)) {
    const changed = srcEl.value !== srcConn || !$('audit-dbs')._cl;
    srcEl.value = srcConn;
    syncCombo(srcEl);
    if (changed || db) {
      const el = $('audit-dbs');
      el.innerHTML = `<div class="muted small pad">${esc(L('Memuat database…', 'Loading databases…'))}</div>`;
      const dbs = await getDbs(srcConn);
      const selected = db ? (dbs.includes(db) ? [db] : []) : (el._cl?.values() || []);
      checklist(el, dbs.map((d) => ({ value: d, label: d })), { placeholder: tt('exp.db_filter', null, 'Cari database…'), selected });
    }
  }
  if (hasOpt(tgtEl, tgtConn)) {
    tgtEl.value = tgtConn;
    syncCombo(tgtEl);
  }
}

async function openCloneFromUpgrade({ srcConn, tgtConn, srcDb } = {}) {
  await go('clone');
  const hasOpt = (sel, val) => !!val && [...sel.options].some((o) => o.value === val);
  const srcEl = $('clone-src');
  const dbEl = $('clone-src-db');
  const tgtEl = $('clone-tgt');
  if (hasOpt(srcEl, srcConn)) {
    const srcChanged = srcEl.value !== srcConn || !dbEl.options.length;
    if (srcChanged) {
      srcEl.value = srcConn;
      syncCombo(srcEl);
      await fillDbSelect(srcEl, dbEl);
    }
    const dbChanged = !!srcDb && hasOpt(dbEl, srcDb) && dbEl.value !== srcDb;
    if (dbChanged) {
      dbEl.value = srcDb;
      syncCombo(dbEl);
      $('clone-tgt-db').value = srcDb;
    }
    if (srcChanged || dbChanged || !$('clone-tables')._cl) {
      await cloneDbChanged();
    }
  }
  if (hasOpt(tgtEl, tgtConn)) {
    tgtEl.value = tgtConn;
    syncCombo(tgtEl);
    renderTgtWarn('clone-tgt-warn', tgtConn);
  }
}

async function openDiffFromUpgrade({ srcConn, srcDb, tgtConn, tgtDb } = {}) {
  await go('diff');
  const hasOpt = (sel, val) => !!val && [...sel.options].some((o) => o.value === val);
  const srcEl = $('diff-src-conn'), srcDbEl = $('diff-src-db');
  const tgtEl = $('diff-tgt-conn'), tgtDbEl = $('diff-tgt-db');
  if (hasOpt(srcEl, srcConn)) {
    srcEl.value = srcConn;
    syncCombo(srcEl);
    await fillDbSelect(srcEl, srcDbEl);
    if (hasOpt(srcDbEl, srcDb)) { srcDbEl.value = srcDb; syncCombo(srcDbEl); }
  }
  if (hasOpt(tgtEl, tgtConn)) {
    tgtEl.value = tgtConn;
    syncCombo(tgtEl);
    await fillDbSelect(tgtEl, tgtDbEl);
    if (hasOpt(tgtDbEl, tgtDb)) { tgtDbEl.value = tgtDb; syncCombo(tgtDbEl); }
  }
  diffUpdateEnv();
}

/* ------------------------------------------------------------- Audit */
$('audit-src').addEventListener('change', safe(async () => {
  const el = $('audit-dbs');
  if (!$('audit-src').value) { el.innerHTML = ''; return; }
  el.innerHTML = `<div class="muted small pad">${esc(L('Memuat database…', 'Loading databases…'))}</div>`;
  const dbs = await getDbs($('audit-src').value);
  checklist(el, dbs.map((d) => ({ value: d, label: d })), { placeholder: tt('exp.db_filter', null, 'Cari database…') });
}));

onConnRefresh(async (connId) => {
  if ($('audit-src').value !== connId) return;
  const keep = $('audit-dbs')._cl?.values() || [];
  const dbs = await getDbs(connId);
  checklist($('audit-dbs'), dbs.map((d) => ({ value: d, label: d })), { placeholder: tt('exp.db_filter', null, 'Cari database…'), selected: keep });
});

function renderAudit(r, target) {
  const [ne, nw, ni] = r.counts;
  const cls = ne ? 'err' : nw ? 'warn' : 'ok';
  target.innerHTML = `
    <div class="card">
      <div class="verdict ${cls}">
        <div class="big">${esc(ne ? L('Ada masalah yang memblokir upgrade', 'Blocking upgrade issues found') : nw ? L('Bisa di-upgrade dengan beberapa penyesuaian', 'Upgradeable with adjustments') : L('Siap di-upgrade', 'Ready to upgrade'))}</div>
        <div class="detail">${ne} error · ${nw} ${L('peringatan', 'warnings')} · ${ni} info</div>
      </div>
      <div class="stats">
        <div class="stat"><div class="k">${esc(L('Sumber', 'Source'))}</div><div class="v">${esc(r.source.major + '.' + r.source.minor + '.' + r.source.patch)}</div><div class="small muted">${esc(r.source.version)}</div></div>
        ${r.target ? `<div class="stat"><div class="k">${esc(L('Tujuan', 'Target'))}</div><div class="v">${esc(r.target.major + '.' + r.target.minor + '.' + r.target.patch)}</div><div class="small muted">${esc(r.target.version)}</div></div>` : ''}
        <div class="stat"><div class="k">Database</div><div class="v">${r.databases.length}</div></div>
        <div class="stat"><div class="k">${esc(L('Tabel', 'Tables'))}</div><div class="v">${fmt(r.databases.reduce((a, d) => a + d.tables, 0))}</div></div>
        <div class="stat"><div class="k">${esc(L('Ukuran', 'Size'))}</div><div class="v">${bytes(r.databases.reduce((a, d) => a + d.size_bytes, 0))}</div></div>
      </div>
      <h3>${esc(L('Ringkasan per database', 'Per-database summary'))}</h3>
      <div class="table-wrap" style="max-height:300px"><table>
        <thead><tr><th>Database</th><th>${esc(L('Tabel', 'Tables'))}</th><th>Engine</th><th>${esc(L('~Baris', '~Rows'))}</th><th>${esc(L('Ukuran', 'Size'))}</th><th>${esc(L('View', 'Views'))}</th><th>${esc(L('Routine', 'Routines'))}</th><th>${esc(L('Trigger', 'Triggers'))}</th><th>${esc(L('Event', 'Events'))}</th></tr></thead>
        <tbody>${r.databases.map((d) => `<tr>
          <td class="mono">${esc(d.name)}</td><td class="num">${d.tables}</td>
          <td>${d.engines.map(([e, n]) => `<span class="badge ${['InnoDB', 'PostgreSQL'].includes(e) ? 'ok' : 'warn'}">${esc(e)} ${n}</span>`).join(' ')}</td>
          <td class="num">${fmt(d.rows_estimate)}</td><td class="num">${bytes(d.size_bytes)}</td><td class="num">${d.views}</td><td class="num">${d.routines}</td><td class="num">${d.triggers}</td><td class="num">${d.events}</td></tr>`).join('')}</tbody>
      </table></div>
      <h3>${esc(L('Temuan', 'Findings'))} <a class="small" data-goto-help="audit">${esc(L('apa artinya?', 'what does this mean?'))}</a></h3>
      ${issuesView(r.issues)}
      <p class="hint" style="margin-top:10px">${esc(L('Laporan:', 'Report:'))} <span class="mono">${esc(r.report_path || '-')}</span></p>
      ${target === $('audit-result') ? `<div class="actions">
        ${!r.target ? `<button type="button" class="btn" id="audit-res-prov">${esc(tt('upg.to_prov', null, '🚀 Siapkan Server LTS…'))}</button>` : ''}
        <button type="button" class="btn ${ne === 0 ? 'primary' : ''}" id="audit-res-clone">${esc(tt('upg.to_clone_next', null, 'Lanjut ke Clone Database →'))}</button>
      </div>` : ''}
    </div>`;
  if (target === $('audit-result')) {
    const provBtn = target.querySelector('#audit-res-prov');
    if (provBtn) provBtn.onclick = () => $('audit-to-prov')?.click();
    const cloneBtn = target.querySelector('#audit-res-clone');
    if (cloneBtn) {
      cloneBtn.onclick = safe(() => openCloneFromUpgrade({
        srcConn: $('audit-src').value || null,
        tgtConn: $('audit-tgt').value || null,
        srcDb: ($('audit-dbs')._cl?.values() || [])[0] || (r.databases.length === 1 ? r.databases[0].name : null),
      }));
    }
  }
}

$('audit-to-prov').onclick = () => {
  const srcConn = $('audit-src').value || null;
  openProvisionDialog(upgradeEngineForConn(srcConn), {
    from: 'audit',
    srcConn,
    tgtConn: $('audit-tgt').value || null,
    srcDb: ($('audit-dbs')._cl?.values() || [])[0] || null,
  });
};
$('audit-to-clone').onclick = safe(() => openCloneFromUpgrade({
  srcConn: $('audit-src').value || null,
  tgtConn: $('audit-tgt').value || null,
  srcDb: ($('audit-dbs')._cl?.values() || [])[0] || null,
}));

$('audit-run').onclick = (e) => busy(e.currentTarget, async () => {
  if (!$('audit-src').value) throw L('Pilih server sumber dulu.', 'Select a source server first.');
  const dbs = $('audit-dbs')._cl?.values() || [];
  $('audit-result').innerHTML = `<div class="card muted">${esc(L('Menjalankan audit… (bisa beberapa detik untuk server dengan banyak tabel)', 'Running audit… (may take a few seconds for large servers)'))}</div>`;
  try {
    const r = await api('audit_upgrade', { srcConn: $('audit-src').value, dbs, tgtConn: $('audit-tgt').value || null });
    renderAudit(r, $('audit-result'));
  } catch (err) { $('audit-result').innerHTML = ''; throw err; }
});

/* ------------------------------------------------------------- Clone */
$('clone-src').addEventListener('change', safe(async () => { await fillDbSelect($('clone-src'), $('clone-src-db')); await cloneDbChanged(); }));
$('clone-src-db').addEventListener('change', safe(cloneDbChanged));
// Opsi khusus MariaDB/MySQL (InnoDB, tanggal nol, ROW_FORMAT, utf8mb4, routine/trigger/event) disembunyikan untuk PostgreSQL.
function cloneApplyEngine() {
  const pg = isPgConn(connById($('clone-src').value));
  document.querySelectorAll('#view-clone [data-mysql-only]').forEach((el) => { el.hidden = pg; });
  document.querySelectorAll('#view-clone [data-pg-only]').forEach((el) => { el.hidden = !pg; });
  $('clone-tgt-db').placeholder = pg ? L('schema tujuan — dibuat otomatis bila belum ada', 'target schema — created automatically if missing') : tt('clone.tgt_db_ph', null, 'dibuat otomatis bila belum ada');
}
$('clone-src').addEventListener('change', cloneApplyEngine);

async function cloneDbChanged({ selected = [] } = {}) {
  cloneApplyEngine();
  const el = $('clone-tables');
  if (!$('clone-src-db').value) { el.innerHTML = `<div class="muted small pad">${esc(tt('clone.pick_db_first', null, 'Pilih database sumber dulu.'))}</div>`; return; }
  el.innerHTML = `<div class="muted small pad">${esc(L('Memuat tabel…', 'Loading tables…'))}</div>`;
  const base = (await getTables($('clone-src').value, $('clone-src-db').value)).filter((t) => t.table_type === 'BASE TABLE');
  checklist(el, base.map((t) => ({ value: t.name, label: t.name, hint: `${t.engine} · ~${fmt(t.rows_estimate)}` })), { placeholder: L('Cari tabel…', 'Search tables…'), selected });
  if (!$('clone-tgt-db').value) $('clone-tgt-db').value = $('clone-src-db').value;
}
onConnRefresh(async (connId) => {
  if ($('clone-src').value !== connId) return;
  const db = $('clone-src-db').value, keep = $('clone-tables')._cl?.values() || [];
  await fillDbSelect($('clone-src'), $('clone-src-db'));
  keepSelected($('clone-src-db'), db);
  await cloneDbChanged({ selected: keep });
});

$('clone-to-prov').onclick = () => {
  const srcConn = $('clone-src').value || null;
  openProvisionDialog(upgradeEngineForConn(srcConn), {
    from: 'clone',
    srcConn,
    tgtConn: $('clone-tgt').value || null,
    srcDb: $('clone-src-db').value || null,
  });
};
$('clone-to-audit').onclick = safe(() => openAuditFromUpgrade({
  srcConn: $('clone-src').value || null,
  tgtConn: $('clone-tgt').value || null,
  db: $('clone-src-db').value || null,
}));

$('clone-run').onclick = async () => {
  const spec = {
    src_conn: $('clone-src').value, src_db: $('clone-src-db').value,
    tgt_conn: $('clone-tgt').value, tgt_db: $('clone-tgt-db').value.trim(),
    tables: $('clone-tables')._cl?.values() || [],
    convert_innodb: $('clone-innodb').checked, fix_zero_dates: $('clone-zero').checked,
    row_format_dynamic: $('clone-dynamic').checked, to_utf8mb4: $('clone-utf8mb4').checked,
    existing: $('clone-existing').value, confirm_drop: false,
    copy_objects: $('clone-objects').checked,
    copy_owner: !!$('clone-owner')?.checked, copy_large_objects: !!$('clone-lo')?.checked,
  };
  if (!spec.src_conn || !spec.src_db) return fail(L('Pilih koneksi & database sumber.', 'Select source connection & database.'));
  if (!spec.tgt_conn || !spec.tgt_db) return fail(L('Pilih koneksi tujuan & isi nama database tujuan.', 'Select target connection & enter target database name.'));
  if (spec.src_conn === spec.tgt_conn && spec.src_db === spec.tgt_db) return fail(L('Sumber dan tujuan tidak boleh database yang sama.', 'Source and target cannot be the same database.'));
  const src = conns.find((c) => c.id === spec.src_conn), tgt = conns.find((c) => c.id === spec.tgt_conn);
  const drop = spec.existing === 'drop';
  const ok = await dialog({
    title: L('Mulai clone database?', 'Start database clone?'),
    body: `<ul>
      <li>${esc(L('Dari', 'From'))} <b>${esc(src.name)}</b> · <span class="mono">${esc(spec.src_db)}</span> <span class="badge ok">${esc(L('hanya dibaca', 'read-only'))}</span></li>
      <li>${esc(L('Ke', 'To'))} <b>${esc(tgt.name)}</b> · <span class="mono">${esc(spec.tgt_db)}</span></li>
      <li>${spec.tables.length ? fmt(spec.tables.length) : L('Semua', 'All')} ${esc(L('tabel · tiap tabel 1 transaksi + verifikasi checksum', 'tables · 1 transaction per table + checksum verification'))}</li>
      ${spec.copy_objects ? `<li>${esc(isPgConn(src) ? L('Tipe enum/domain & fungsi dibuat sebelum tabel; view, materialized view & trigger dibuat setelah data selesai (trigger tidak aktif saat data disalin). Tipe composite/range, sequence mandiri, tabel berpartisi & hak akses (GRANT, hanya untuk role yang ada di tujuan) ikut disalin; agregat biasa & tipe dasar buatan ikut disalin (agregat ordered-set TIDAK; tipe dasar berbahasa C butuh library di tujuan)', 'Enum/domain types & functions are created before tables; views, materialized views & triggers after the data completes (triggers do not fire while data is copied). Composite/range types, standalone sequences, partitioned tables & privileges (GRANTs, only for roles that exist on the target) are copied; plain aggregates & user-defined base types are copied (ordered-set aggregates are NOT; C-language base types need their library on the target)') : L('View, routine, trigger & event disalin setelah data selesai (event dibuat nonaktif)', 'Views, routines, triggers & events copied after data completes (events disabled)'))}</li>` : ''}
      ${spec.copy_owner && isPgConn(src) ? `<li>${esc(L('Owner objek dipindahkan ke role yang sama dengan sumber (hanya role yang ada di tujuan)', 'Object owners are moved to the same roles as the source (only roles that exist on the target)'))}</li>` : ''}
      ${spec.copy_large_objects && isPgConn(src) ? `<li>${esc(L('SEMUA large object database sumber disalin dengan OID yang sama (milik seluruh database, bukan hanya schema ini); OID yang sudah ada dengan isi berbeda tidak ditimpa', 'ALL large objects of the source database are copied with the same OID (database-wide, not just this schema); an existing OID with different content is not overwritten'))}</li>` : ''}
      ${drop ? `<li class="danger-text"><b>${esc(L('Tabel bernama sama di tujuan akan di-DROP (dihapus permanen).', 'Existing target tables with matching names will be DROPPED permanently.'))}</b></li>` : `<li>${esc(L('Tabel yang sudah ada di tujuan dilewati.', 'Existing target tables will be skipped.'))}</li>`}
    </ul>`,
    ack: drop ? L(`Saya paham tabel di ${spec.tgt_db} yang bernama sama akan dihapus permanen.`, `I understand matching tables in ${spec.tgt_db} will be permanently dropped.`) : null,
    yes: tt('clone.run', null, 'Mulai Clone'), danger: drop,
  });
  if (!ok) return;
  spec.confirm_drop = drop;
  showProgress(L('Clone database…', 'Cloning database…'));
  try {
    const r = await api('run_clone', { spec });
    renderClone(r, $('clone-result'));
    delete cache.dbs[spec.tgt_conn];
    dropTableCache(spec.tgt_conn, spec.tgt_db);
    toast(r.ok ? L('Clone selesai.', 'Clone completed.') : L('Clone selesai dengan masalah — lihat hasil.', 'Clone finished with issues — see results.'), r.ok ? 'ok' : 'err');
  } catch (e) { fail(e); }
  finally { hideProgress(); }
};

function verdictClass(v) {
  if (v === 'TERVERIFIKASI') return 'ok';
  if (['TERVERIFIKASI_KONVERSI', 'JUMLAH_SAJA', 'DIBATALKAN'].includes(v)) return 'warn';
  return 'err';
}
const getVerdictLabel = (v) => ({
  TERVERIFIKASI: L('Terverifikasi identik', 'Verified identical'),
  TERVERIFIKASI_KONVERSI: L('Cocok (dengan konversi tipe)', 'Matched (with type conversion)'),
  JUMLAH_SAJA: L('Jumlah baris cocok', 'Row count matched'),
  TIDAK_COCOK: L('TIDAK COCOK', 'MISMATCH'),
  GAGAL: L('Gagal', 'Failed'),
  DIBATALKAN: L('Dibatalkan', 'Canceled'),
}[v] || v);

function renderClone(r, target) {
  const st = (s) => s === 'ok' ? 'ok' : s === 'dilewati' ? 'info' : s === 'peringatan' ? 'warn' : 'err';
  const objs = r.objects || [];
  const what = r.kind === 'merge' ? L('Penggabungan', 'Merge') : 'Clone';
  // Gabung: tampilkan asal objek di bawah nama tujuannya.
  const nm = (t) => `${esc(t.table)}${t.source ? `<div class="hint">${esc(L('dari', 'from'))} ${esc(t.source)}</div>` : ''}`;
  target.innerHTML = `
    <div class="card">
      <div class="verdict ${r.ok ? 'ok' : 'err'}">
        <div class="big">${r.ok ? L(`✓ ${what} selesai`, `✓ ${what} completed`) : L(`${what} selesai dengan masalah`, `${what} finished with issues`)}</div>
        <div class="detail">${esc(r.summary)} · ${dur(r.duration_ms)}</div>
      </div>
      ${r.issues.length ? issuesView(r.issues) : ''}
      <h3>${esc(L('Tabel', 'Tables'))}</h3>
      <div class="table-wrap"><table>
        <thead><tr><th>${esc(L('Tabel', 'Table'))}</th><th>Status</th><th>${esc(L('Baris', 'Rows'))}</th><th>${esc(L('Verifikasi', 'Verification'))}</th><th>${esc(L('Keterangan', 'Details'))}</th></tr></thead>
        <tbody>${r.tables.map((t) => `<tr>
          <td class="mono">${nm(t)}</td>
          <td><span class="badge ${st(t.status)}">${esc(t.status.toUpperCase())}</span></td>
          <td class="num">${fmt(t.rows)}</td>
          <td>${t.verdict ? `<span class="badge ${verdictClass(t.verdict)}">${esc(getVerdictLabel(t.verdict))}</span>` : ''}</td>
          <td class="small" style="white-space:pre-wrap">${esc(t.message)}</td></tr>`).join('') || `<tr><td colspan="5" class="muted">${esc(L('Tidak ada tabel.', 'No tables.'))}</td></tr>`}</tbody>
      </table></div>
      ${r.foreign_keys.length ? `<h3>Foreign key</h3>
      <div class="table-wrap"><table>
        <thead><tr><th>${esc(L('Tabel', 'Table'))}</th><th>Status</th><th>Constraint</th><th>${esc(L('Keterangan', 'Details'))}</th></tr></thead>
        <tbody>${r.foreign_keys.map((t) => `<tr><td class="mono">${esc(t.table)}</td>
          <td><span class="badge ${st(t.status)}">${esc(t.status.toUpperCase())}</span></td>
          <td class="mono">${esc(t.ddl)}</td><td class="small">${esc(t.message)}</td></tr>`).join('')}</tbody>
      </table></div>` : ''}
      ${objs.length ? `<h3>${esc(L('View, routine, trigger & event', 'Views, routines, triggers & events'))}</h3>
      <div class="table-wrap"><table>
        <thead><tr><th>${esc(L('Jenis', 'Type'))}</th><th>${esc(L('Nama', 'Name'))}</th><th>Status</th><th>${esc(L('Keterangan', 'Details'))}</th></tr></thead>
        <tbody>${objs.map((t) => `<tr><td><span class="badge">${esc(t.verdict)}</span></td><td class="mono">${nm(t)}</td>
          <td><span class="badge ${st(t.status)}">${esc(t.status.toUpperCase())}</span></td>
          <td class="small" style="white-space:pre-wrap" title="${esc(t.ddl)}">${esc(t.message)}</td></tr>`).join('')}</tbody>
      </table></div>` : ''}
      <p class="hint" style="margin-top:10px">${esc(L('Laporan:', 'Report:'))} <span class="mono">${esc(r.report_path || '-')}</span></p>
      ${target === $('clone-result') ? `<div class="actions">
        <button type="button" class="btn" id="clone-res-audit">${esc(tt('upg.reaudit', null, '← Audit Ulang'))}</button>
        <button type="button" class="btn ${r.ok ? 'primary' : ''}" id="clone-res-diff">${esc(tt('upg.to_diff', null, 'Bandingkan Skema →'))}</button>
      </div>` : ''}
    </div>`;
  if (target === $('clone-result')) {
    const auditBtn = target.querySelector('#clone-res-audit');
    if (auditBtn) {
      auditBtn.onclick = safe(() => openAuditFromUpgrade({
        srcConn: $('clone-src').value || null,
        tgtConn: $('clone-tgt').value || null,
        db: $('clone-src-db').value || null,
      }));
    }
    const diffBtn = target.querySelector('#clone-res-diff');
    if (diffBtn) {
      diffBtn.onclick = safe(() => openDiffFromUpgrade({
        srcConn: $('clone-src').value || null,
        srcDb: $('clone-src-db').value || null,
        tgtConn: $('clone-tgt').value || null,
        tgtDb: $('clone-tgt-db').value.trim() || null,
      }));
    }
  }
}

/* ------------------------------------------------------------- Gabung database */
// Per database: { on, prefix, edited } — prefix yang diubah manual tidak ditimpa saran otomatis.
const mg = { dbs: [], rows: {} };
const SYSTEM_DBS = ['information_schema', 'performance_schema', 'mysql', 'sys'];

/** Saran prefix: database "induk" (mis. `app`) tanpa prefix, `app_hr` → `hr_`, lainnya `nama_`. */
function mergeDefaultPrefix(db, selected) {
  const clean = (s) => s.replace(/[^A-Za-z0-9_$]/g, '_');
  const base = selected.filter((b) => b !== db && db.startsWith(b + '_')).sort((x, y) => y.length - x.length)[0];
  if (base) return clean(db.slice(base.length + 1)) + '_';
  if (selected.some((o) => o !== db && o.startsWith(db + '_'))) return '';
  return clean(db) + '_';
}

onConnRefresh(async (connId) => {
  if ($('merge-src').value !== connId) return;
  mg.dbs = (await getDbs(connId)).filter((d) => !SYSTEM_DBS.includes(d.toLowerCase()));
  for (const d of mg.dbs) mg.rows[d] ||= { on: false, prefix: '', edited: false };
  for (const d of Object.keys(mg.rows)) if (!mg.dbs.includes(d)) delete mg.rows[d];
  mergeRender();
});

function mergeSelected() { return mg.dbs.filter((d) => mg.rows[d]?.on); }

function mergeRender() {
  const el = $('merge-dbs');
  if (!mg.dbs.length) { el.innerHTML = `<div class="muted small pad">${esc(tt('merge.pick_src_first', null, 'Pilih koneksi sumber dulu.'))}</div>`; return; }
  const sel = mergeSelected();
  for (const d of sel) if (!mg.rows[d].edited) mg.rows[d].prefix = mergeDefaultPrefix(d, sel);
  const qv = (el.querySelector('.cl-head input')?.value || '').toLowerCase();
  if (!el.querySelector('.cl-head')) {
    el.innerHTML = `<div class="cl-head"><input placeholder="${esc(tt('exp.db_filter', null, 'Cari database…'))}"><span class="cl-count"></span></div><div class="cl-body"></div>`;
    el.querySelector('.cl-head input').addEventListener('input', mergeRender);
  } else {
    el.querySelector('.cl-head input').placeholder = tt('exp.db_filter', null, 'Cari database…');
  }
  const vis = mg.dbs.filter((d) => !qv || d.toLowerCase().includes(qv));
  el.querySelector('.cl-body').innerHTML = vis.map((d) => {
    const r = mg.rows[d];
    return `<div class="merge-row" data-db="${esc(d)}">
      <label class="check" title="${esc(d)}"><input type="checkbox" ${r.on ? 'checked' : ''}> ${esc(d)}</label>
      <input class="merge-prefix mono" value="${esc(r.on ? r.prefix : '')}" placeholder="${r.on ? esc(L('(tanpa prefix)', '(no prefix)')) : ''}" ${r.on ? '' : 'disabled'} aria-label="${esc(L(`Prefix untuk ${d}`, `Prefix for ${d}`))}">
    </div>`;
  }).join('') || `<div class="muted small pad">${esc(L('Tidak ada database.', 'No databases.'))}</div>`;
  el.querySelector('.cl-count').textContent = L(`${fmt(sel.length)} dari ${fmt(mg.dbs.length)} database dipilih`, `${fmt(sel.length)} of ${fmt(mg.dbs.length)} databases selected`);
  $('merge-plan').innerHTML = '';
}

$('merge-dbs').addEventListener('change', (e) => {
  const row = e.target.closest('.merge-row');
  if (!row || e.target.type !== 'checkbox') return;
  const r = mg.rows[row.dataset.db];
  r.on = e.target.checked;
  if (!r.on) r.edited = false;
  mergeRender();
});
$('merge-dbs').addEventListener('input', (e) => {
  if (!e.target.classList.contains('merge-prefix')) return;
  const r = mg.rows[e.target.closest('.merge-row').dataset.db];
  r.prefix = e.target.value.trim();
  r.edited = true;
  $('merge-plan').innerHTML = '';
});

// Opsi khusus MariaDB/MySQL disembunyikan untuk PostgreSQL (schema digabung ke satu schema).
function mergeApplyEngine() {
  const pg = isPgConn(connById($('merge-src').value));
  document.querySelectorAll('#view-merge [data-mysql-only]').forEach((el) => { el.hidden = pg; });
  document.querySelectorAll('#view-merge [data-pg-only]').forEach((el) => { el.hidden = !pg; });
  $('merge-tgt-db').placeholder = pg ? L('schema tujuan — dibuat otomatis bila belum ada', 'target schema — created automatically if missing') : tt('clone.tgt_db_ph', null, 'dibuat otomatis bila belum ada');
}
$('merge-src').addEventListener('change', mergeApplyEngine);

$('merge-src').addEventListener('change', safe(async () => {
  mg.dbs = [];
  mg.rows = {};
  $('merge-dbs').innerHTML = '';
  if ($('merge-src').value) {
    $('merge-dbs').innerHTML = `<div class="muted small pad">${esc(L('Memuat database…', 'Loading databases…'))}</div>`;
    mg.dbs = (await getDbs($('merge-src').value)).filter((d) => !SYSTEM_DBS.includes(d.toLowerCase()));
    for (const d of mg.dbs) mg.rows[d] = { on: false, prefix: '', edited: false };
    $('merge-dbs').innerHTML = '';
  }
  mergeRender();
}));

function mergeSpec() {
  return {
    src_conn: $('merge-src').value,
    sources: mergeSelected().map((db) => ({ db, prefix: mg.rows[db].prefix, tables: [] })),
    tgt_conn: $('merge-tgt').value, tgt_db: $('merge-tgt-db').value.trim(),
    convert_innodb: $('merge-innodb').checked, fix_zero_dates: $('merge-zero').checked,
    row_format_dynamic: $('merge-dynamic').checked, to_utf8mb4: $('merge-utf8mb4').checked,
    existing: $('merge-existing').value, confirm_drop: false,
    copy_objects: $('merge-objects').checked,
  };
}

function mergeCheck(spec) {
  if (!spec.src_conn) throw L('Pilih koneksi sumber.', 'Select a source connection.');
  if (spec.sources.length < 1) throw L('Centang minimal satu database sumber.', 'Check at least one source database.');
  if (!spec.tgt_conn || !spec.tgt_db) throw L('Pilih koneksi tujuan & isi nama database tujuan.', 'Select target connection & enter target database name.');
  if (spec.src_conn === spec.tgt_conn && spec.sources.some((s) => s.db === spec.tgt_db)) throw L('Database tujuan tidak boleh salah satu database sumber di server yang sama.', 'Target database cannot be one of the source databases on the same server.');
  const bad = spec.sources.find((s) => !/^[A-Za-z0-9_$]*$/.test(s.prefix));
  if (bad) throw L(`Prefix "${bad.prefix}" untuk ${bad.db} hanya boleh huruf, angka, _ atau $.`, `Prefix "${bad.prefix}" for ${bad.db} may only contain letters, digits, _ or $.`);
}

function renderMergePlan(p, target) {
  const act = { buat: ['ok', L('BUAT', 'CREATE')], lewati: ['info', L('LEWATI', 'SKIP')], drop: ['err', L('DROP & BUAT', 'DROP & CREATE')], bentrok: ['err', L('BENTROK', 'CONFLICT')] };
  // Bentrok dulu agar terlihat walau daftarnya panjang.
  const items = [...p.items].sort((a, b) => (a.action === 'bentrok' ? 0 : 1) - (b.action === 'bentrok' ? 0 : 1));
  const n = (k) => p.items.filter((i) => i.kind === 'TABLE' && i.action === k).length;
  target.innerHTML = `
    <div class="card">
      <div class="verdict ${p.ok ? 'ok' : 'err'}">
        <div class="big">${esc(p.ok ? L('✓ Pemetaan siap', '✓ Merge plan ready') : L('Ada bentrok — perbaiki prefix dulu', 'Name conflicts found — adjust prefixes first'))}</div>
        <div class="detail">${fmt(p.items.length)} ${esc(L(`objek · tabel: ${fmt(n('buat'))} dibuat, ${fmt(n('lewati'))} dilewati, ${fmt(n('drop'))} di-DROP, ${fmt(n('bentrok'))} bentrok`, `objects · tables: ${fmt(n('buat'))} create, ${fmt(n('lewati'))} skip, ${fmt(n('drop'))} DROP, ${fmt(n('bentrok'))} conflict`))}</div>
      </div>
      ${p.issues.length ? issuesView(p.issues) : ''}
      <h3>${esc(L('Pemetaan nama', 'Name mapping'))}</h3>
      <div class="table-wrap" style="max-height:360px"><table>
        <thead><tr><th>${esc(L('Jenis', 'Type'))}</th><th>${esc(L('Asal', 'Source'))}</th><th>${esc(L('Nama tujuan', 'Target name'))}</th><th>${esc(L('Aksi', 'Action'))}</th></tr></thead>
        <tbody>${items.map((i) => `<tr><td><span class="badge">${esc(i.kind)}</span></td>
          <td class="mono">${esc(i.src_db)}.${esc(i.name)}</td><td class="mono">${esc(i.tgt_name)}</td>
          <td><span class="badge ${act[i.action]?.[0] || ''}">${esc(act[i.action]?.[1] || i.action)}</span></td></tr>`).join('')
          || `<tr><td colspan="4" class="muted">${esc(L('Tidak ada objek.', 'No objects.'))}</td></tr>`}</tbody>
      </table></div>
    </div>`;
}

$('merge-preview').onclick = (e) => busy(e.currentTarget, async () => {
  const spec = mergeSpec();
  mergeCheck(spec);
  $('merge-result').innerHTML = '';
  renderMergePlan(await api('preflight_merge', { spec }), $('merge-plan'));
});

$('merge-run').onclick = async () => {
  const spec = mergeSpec();
  try { mergeCheck(spec); } catch (e) { return fail(e); }
  let plan;
  try { plan = await api('preflight_merge', { spec }); } catch (e) { return fail(e); }
  renderMergePlan(plan, $('merge-plan'));
  if (!plan.ok) return fail(L('Ada bentrok nama atau nama terlalu panjang — lihat pratinjau, lalu ubah prefix.', 'Name conflicts or overly long names detected — check preview and adjust prefixes.'));
  const src = conns.find((c) => c.id === spec.src_conn), tgt = conns.find((c) => c.id === spec.tgt_conn);
  const drop = spec.existing === 'drop';
  const pgm = isPgConn(src);
  const tables = plan.items.filter((i) => i.kind === 'TABLE');
  const ok = await dialog({
    title: L('Mulai gabung database?', 'Start merging databases?'),
    body: `<ul>
      <li>${esc(L('Dari', 'From'))} <b>${esc(src.name)}</b> · ${spec.sources.map((s) => `<span class="mono">${esc(s.db)}</span> → <span class="mono">${esc(s.prefix || L('(tanpa prefix)', '(no prefix)'))}</span>`).join(', ')} <span class="badge ok">${esc(L('hanya dibaca', 'read-only'))}</span></li>
      <li>${esc(L('Ke', 'To'))} <b>${esc(tgt.name)}</b> · <span class="mono">${esc(spec.tgt_db)}</span></li>
      <li>${fmt(tables.length)} ${esc(L('tabel · tiap tabel 1 transaksi + verifikasi checksum · FK dipasang setelah semua data masuk', 'tables · 1 transaction per table + checksum verification · FKs attached last'))}</li>
      ${pgm ? `<li>${esc(L('Tiap schema disalin dulu ke schema sementara di database tujuan, lalu SEMUA objek diberi prefix dan dipindah ke schema tujuan dalam satu transaksi (gagal = tidak ada yang berubah). Isi fungsi tidak ditulis ulang.', 'Each schema is first cloned into a temporary schema in the target database, then ALL objects are prefixed and moved into the target schema in one transaction (failure = nothing changes). Function bodies are not rewritten.'))}</li>`
        : (spec.copy_objects ? `<li>${esc(L('View, routine, trigger & event diberi prefix dan disalin setelah data selesai (event dibuat nonaktif)', 'Views, routines, triggers & events prefixed and copied after data completes (events disabled)'))}</li>` : '')}
      ${drop ? `<li class="danger-text"><b>${esc(L('Tabel bernama sama di tujuan akan di-DROP (dihapus permanen).', 'Existing target tables with matching names will be DROPPED permanently.'))}</b></li>` : `<li>${esc(L('Tabel yang sudah ada di tujuan dilewati.', 'Existing target tables will be skipped.'))}</li>`}
    </ul>`,
    ack: drop ? L(`Saya paham tabel di ${spec.tgt_db} yang bernama sama akan dihapus permanen.`, `I understand matching tables in ${spec.tgt_db} will be permanently dropped.`) : null,
    yes: tt('merge.run', null, 'Mulai Gabung'), danger: drop,
  });
  if (!ok) return;
  spec.confirm_drop = drop;
  showProgress(L('Gabung database…', 'Merging databases…'));
  try {
    const r = await api('run_merge', { spec });
    $('merge-plan').innerHTML = '';
    renderClone(r, $('merge-result'));
    delete cache.dbs[spec.tgt_conn];
    dropTableCache(spec.tgt_conn, spec.tgt_db);
    toast(r.ok ? L('Penggabungan selesai.', 'Merge completed.') : L('Penggabungan selesai dengan masalah — lihat hasil.', 'Merge finished with issues — see results.'), r.ok ? 'ok' : 'err');
  } catch (e) { fail(e); }
  finally { hideProgress(); }
};

/* ------------------------------------------------------------- Transfer kustom */
// lkTables/lkCols: daftar tabel & kolom untuk langkah lookup, per sisi ('src' | 'tgt').
const tr = {
  baseSrcCols: [], srcCols: [], tgtCols: [], map: {},
  joins: [], joinCols: {}, joinLoading: new Set(),
  lkTables: { src: [], tgt: [] }, lkCols: {}, lkLoading: new Set(), vmCounts: {},
  saved: [], savedId: null, savedBase: '', loadingSaved: false,
  mapFilter: 'all', issueCols: {},
};
const getTransforms = () => [
  ['trim', L('Hapus spasi tepi (TRIM)', 'Trim whitespace (TRIM)')],
  ['null_if_empty', L('Teks kosong → NULL', 'Empty string → NULL')],
  ['zero_date_null', L('Tanggal 0000-00-00 → NULL', 'Dates 0000-00-00 → NULL')],
  ['strip_html', L('Hapus tag HTML', 'Strip HTML tags')],
  ['upper', L('HURUF BESAR', 'UPPERCASE')],
  ['lower', L('huruf kecil', 'lowercase')],
  ['digits_only', L('Hapus selain angka (mis. NIK)', 'Digits only (e.g. ID numbers)')],
  ['bool_to_01', L('Boolean teks (Y/N, Ya/Tidak, true/false → 1/0)', 'Text boolean (Y/N, true/false → 1/0)')],
  ['mmyyyy_to_yyyymm', 'MMYYYY → YYYYMM (032025 → 202503)'],
  ['yyyymm_to_mmyyyy', 'YYYYMM → MMYYYY (202503 → 032025)'],
  ['truncate_len', L('Potong sesuai panjang kolom (LEFT)', 'Truncate to column length (LEFT)')],
];

function trSyncSideLabels() {
  for (const side of ['src', 'tgt']) {
    const lbl = $(`tr-${side}-db-lbl`);
    if (!lbl) continue;
    const eng = connEngine(connById($(`tr-${side}`).value));
    lbl.textContent = eng === 'postgres' ? 'Schema' : 'Database';
  }
}

$('tr-src').addEventListener('change', safe(async () => { if (tr.loadingSaved) return; trSyncSideLabels(); await fillDbSelect($('tr-src'), $('tr-src-db')); await trDbChanged('src'); }));
$('tr-tgt').addEventListener('change', safe(async () => { renderTgtWarn('tr-tgt-warn', $('tr-tgt').value); if (tr.loadingSaved) return; trSyncSideLabels(); await fillDbSelect($('tr-tgt'), $('tr-tgt-db')); await trDbChanged('tgt'); }));
$('tr-src-db').addEventListener('change', safe(() => { if (!tr.loadingSaved) return trDbChanged('src'); }));
$('tr-tgt-db').addEventListener('change', safe(() => { if (!tr.loadingSaved) return trDbChanged('tgt'); }));
$('tr-src-table').addEventListener('change', safe(() => { if (!tr.loadingSaved) return trLoadCols(); }));
$('tr-tgt-table').addEventListener('change', safe(() => { if (!tr.loadingSaved) return trLoadCols(); }));

async function trDbChanged(side) {
  await fillTableSelect($(`tr-${side}`), $(`tr-${side}-db`), $(`tr-${side}-table`), { includeViews: side === 'src' });
  await trLoadCols();
}

const mapKey = () => `map:${$('tr-src').value}|${$('tr-src-db').value}.${$('tr-src-table').value}->${$('tr-tgt').value}|${$('tr-tgt-db').value}.${$('tr-tgt-table').value}`;
const saveMap = () => {
  const activeJoins = tr.joins.filter((j) => j.table && j.alias);
  ls.set(mapKey(), activeJoins.length ? { map: tr.map, joins: activeJoins } : tr.map);
  trRenderSavedBar();
};

function trRebuildSrcCols() {
  const cols = [...tr.baseSrcCols];
  for (const j of tr.joins) {
    if (!j.table || !j.alias) continue;
    for (const c of (tr.joinCols[j.table] || [])) {
      cols.push({ ...c, name: `${j.alias}.${c.name}`, _joinTable: j.table, _bare: c.name });
    }
  }
  tr.srcCols = cols;
}

function trNextJoinAlias() {
  const used = new Set(['s', ...tr.joins.map((j) => (j.alias || '').toLowerCase())]);
  let n = 1;
  while (used.has(`j${n}`)) n++;
  return `j${n}`;
}

async function trFetchJoinCols(table) {
  if (!table || tr.joinCols[table] || tr.joinLoading.has(table)) return;
  tr.joinLoading.add(table);
  try {
    tr.joinCols[table] = await getCols($('tr-src').value, $('tr-src-db').value, table);
    trRebuildSrcCols();
  } catch (e) { fail(e); } finally { tr.joinLoading.delete(table); }
}

async function trEnsureAllJoinCols(joins) {
  const tables = [...new Set((joins || []).map((j) => j.table).filter(Boolean))];
  await Promise.all(tables.map((t) => trFetchJoinCols(t)));
  trRebuildSrcCols();
}

function trLeftColsBefore(idx) {
  const cols = [...tr.baseSrcCols];
  for (let i = 0; i < idx; i++) {
    const j = tr.joins[i];
    if (!j?.table || !j.alias) continue;
    for (const c of (tr.joinCols[j.table] || [])) cols.push({ ...c, name: `${j.alias}.${c.name}` });
  }
  return cols;
}

function trSuggestJoinOn(j, idx) {
  const leftCols = trLeftColsBefore(idx);
  const rightCols = tr.joinCols[j.table] || [];
  if (!rightCols.length) return;
  const rByLower = new Map(rightCols.map((c) => [c.name.toLowerCase(), c.name]));
  const matches = leftCols.filter((c) => rByLower.has(c.name.toLowerCase()));
  const pick = matches.find((c) => c.name.toLowerCase() !== 'id') || matches[0];
  if (pick) j.on = [{ left: pick.name, right: rByLower.get(pick.name.toLowerCase()) }];
}

function renderJoins() {
  const wrap = $('tr-joins-wrap'), list = $('tr-joins-list');
  if (!wrap || !list) return;
  const ready = Boolean($('tr-src-table').value && $('tr-tgt-table').value);
  wrap.hidden = !ready;
  if (!ready || !tr.joins.length) { list.innerHTML = ''; return; }
  const srcTables = tr.lkTables.src || [];
  list.innerHTML = tr.joins.map((j, idx) => {
    const leftCols = trLeftColsBefore(idx);
    const rightCols = j.table ? (tr.joinCols[j.table] || []) : [];
    const onPairs = j.on?.length ? j.on : [{ left: '', right: '' }];
    const tblOpts = `<option value="">${esc(L('— pilih tabel join —', '— select join table —'))}</option>` + srcTables.map((t) =>
      `<option value="${esc(t)}" ${t === j.table ? 'selected' : ''}>${esc(t)}</option>`).join('');
    const leftOpts = (sel) => `<option value="">${esc(L('— kolom kiri (s) —', '— left column (s) —'))}</option>` + leftCols.map((c) =>
      `<option value="${esc(c.name)}" ${c.name === sel ? 'selected' : ''}>${esc(c.name)} (${esc(c.col_type)})</option>`).join('');
    const rightOpts = (sel) => `<option value="">${esc(L('— kolom kanan —', '— right column —'))}</option>` + rightCols.map((c) =>
      `<option value="${esc(c.name)}" ${c.name === sel ? 'selected' : ''}>${esc(c.name)} (${esc(c.col_type)})</option>`).join('');
    return `<div class="tr-join-row" data-ji="${idx}">
      <div class="tr-join-top">
        <select data-ji="${idx}" data-jk="kind">
          <option value="LEFT" ${j.kind !== 'INNER' ? 'selected' : ''}>${esc(L('LEFT JOIN (full data utama)', 'LEFT JOIN (preserve all primary rows)'))}</option>
          <option value="INNER" ${j.kind === 'INNER' ? 'selected' : ''}>${esc(L('INNER JOIN (hanya yang cocok)', 'INNER JOIN (matching only)'))}</option>
        </select>
        <select data-ji="${idx}" data-jk="table">${tblOpts}</select>
        <span class="hint">AS</span>
        <input class="tr-join-alias" data-ji="${idx}" data-jk="alias" value="${esc(j.alias)}" placeholder="j1" maxlength="32" title="${esc(L('Alias tabel join (contoh: j1, j2)', 'Join table alias (e.g. j1, j2)'))}">
        <label class="check small" title="${esc(L('Cocokkan kunci tanpa peka spasi tepi dan huruf besar/kecil', 'Match keys ignoring leading/trailing whitespace and case'))}"><input type="checkbox" data-ji="${idx}" data-jk="loose" ${j.loose ? 'checked' : ''}> ${esc(L('Abaikan spasi & huruf', 'Ignore case & spaces'))}</label>
        <span class="spacer"></span>
        <button class="btn small ghost" type="button" data-ji="${idx}" data-jk="add-on">${esc(L('+ kunci ON', '+ ON key'))}</button>
        <button class="btn small danger ghost" type="button" data-ji="${idx}" data-jk="rm-join" title="${esc(L('Hapus JOIN ini', 'Remove JOIN'))}">✕</button>
      </div>
      <div class="tr-join-on-list">
        ${onPairs.map((p, oi) => `<div class="tr-join-on-row">
          <span class="hint mono">${oi === 0 ? 'ON' : 'AND'}</span>
          <select data-ji="${idx}" data-oi="${oi}" data-jk="on-left">${leftOpts(p.left)}</select>
          <span class="hint">=</span>
          <select data-ji="${idx}" data-oi="${oi}" data-jk="on-right">${rightOpts(p.right)}</select>
          ${onPairs.length > 1 ? `<button class="btn small ghost" type="button" data-ji="${idx}" data-oi="${oi}" data-jk="rm-on" title="${esc(L('Hapus kunci', 'Remove key'))}">✕</button>` : ''}
        </div>`).join('')}
      </div>
    </div>`;
  }).join('');
  enhanceNames(list, 'select[data-jk="table"]', 220);
  enhanceNames(list, 'select[data-jk="on-left"], select[data-jk="on-right"]', 210);
}

async function trFetchCols() {
  [tr.baseSrcCols, tr.tgtCols] = await Promise.all([
    api('list_columns', { connId: $('tr-src').value, dbName: $('tr-src-db').value, table: $('tr-src-table').value }),
    api('list_columns', { connId: $('tr-tgt').value, dbName: $('tr-tgt-db').value, table: $('tr-tgt-table').value }),
  ]);
  const [ts, tt] = await Promise.all([getTables($('tr-src').value, $('tr-src-db').value), getTables($('tr-tgt').value, $('tr-tgt-db').value)]);
  tr.lkTables = {
    src: ts.filter((t) => t.table_type === 'BASE TABLE' || t.table_type === 'VIEW').map((t) => t.name),
    tgt: tt.filter((t) => t.table_type === 'BASE TABLE').map((t) => t.name),
  };
  tr.lkCols = {};
  tr.vmCounts = {};
  trRebuildSrcCols();
}

onConnRefresh(async (connId) => {
  let touched = false, lost = false;
  for (const side of ['src', 'tgt']) {
    if ($(`tr-${side}`).value !== connId) continue;
    touched = true;
    const dbSel = $(`tr-${side}-db`), tSel = $(`tr-${side}-table`);
    const db = dbSel.value, table = tSel.value;
    await fillDbSelect($(`tr-${side}`), dbSel);
    keepSelected(dbSel, db);
    await fillTableSelect($(`tr-${side}`), dbSel, tSel, { includeViews: side === 'src' });
    keepSelected(tSel, table);
    if (table && tSel.value !== table) lost = true;
  }
  if (!touched || !$('tr-src-table').value || !$('tr-tgt-table').value) return;
  if (lost) { await trLoadCols(); return; }   // tabel yang dipakai sudah tidak ada: tampilkan ulang dari awal
  tr.joinCols = {};
  await trFetchCols();                          // kolom baru ikut terlihat; pemetaan yang sudah diisi tetap
  await trEnsureAllJoinCols(tr.joins);
  renderJoins();
  renderMapping();
});

async function trLoadCols() {
  if (tr.loadingSaved) return;
  tr.issueCols = {};
  tr.mapFilter = 'all';
  $$('#tr-map-chips .tr-chip').forEach((b) => b.classList.toggle('active', b.dataset.mfilter === 'all'));
  invalidatePreflight();
  $('tr-result').innerHTML = '';
  const ready = $('tr-src-table').value && $('tr-tgt-table').value;
  if ($('tr-joins-wrap')) $('tr-joins-wrap').hidden = !ready;
  $('tr-mapping-card').hidden = $('tr-options-card').hidden = !ready;
  $('tr-sticky-bar').hidden = !ready;
  tr.joins = [];
  tr.joinCols = {};
  if (!ready) {
    tr.baseSrcCols = []; tr.srcCols = []; tr.tgtCols = []; tr.map = {}; tr.savedId = null; tr.savedBase = '';
    renderJoins();
    trRenderSavedBar();
    return;
  }
  await trFetchCols();
  const matchSaved = tr.saved.find((x) =>
    x.src_db === $('tr-src-db').value && x.src_table === $('tr-src-table').value &&
    x.tgt_db === $('tr-tgt-db').value && x.tgt_table === $('tr-tgt-table').value);
  const rawSaved = ls.get(mapKey());
  const savedMap = rawSaved && rawSaved.map && Array.isArray(rawSaved.joins) ? rawSaved.map : rawSaved;
  const savedJoins = rawSaved && rawSaved.map && Array.isArray(rawSaved.joins) ? rawSaved.joins : [];
  tr.map = {};
  if (savedMap && Object.keys(savedMap).length) {
    if (savedJoins.length) {
      tr.joins = savedJoins;
      await trEnsureAllJoinCols(tr.joins);
    }
    const srcNames = new Set(tr.srcCols.map((c) => c.name));
    for (const [t, m] of Object.entries(savedMap)) {
      if (tr.tgtCols.some((c) => c.name === t) && (m.sources || []).every((s) => srcNames.has(s))) tr.map[t] = m;
    }
    if (matchSaved) {
      tr.savedId = matchSaved.id;
      tr.savedBase = trSnap(matchSaved);
      $('tr-saved').value = matchSaved.id;
      syncCombo($('tr-saved'));
    } else {
      tr.savedId = null;
      tr.savedBase = '';
    }
    renderJoins();
    renderMapping();
    toast(L('Pemetaan terakhir untuk pasangan tabel ini dipulihkan.', 'Restored last mapping for this table pair.'));
  } else if (matchSaved) {
    await trApplySaved(matchSaved, { keepId: true });
  } else {
    tr.savedId = null;
    tr.savedBase = '';
    $('tr-saved').value = '';
    syncCombo($('tr-saved'));
    renderJoins();
    autoMap();
  }
}

function autoMap() {
  const byLower = Object.fromEntries(tr.baseSrcCols.map((c) => [c.name.toLowerCase(), c]));
  const joinByLower = {};
  for (const c of tr.srcCols) {
    if (c._bare && !joinByLower[c._bare.toLowerCase()]) joinByLower[c._bare.toLowerCase()] = c;
  }
  let n = 0;
  tr.tgtCols.forEach((t) => {
    const s = byLower[t.name.toLowerCase()] || joinByLower[t.name.toLowerCase()];
    if (s && !tr.map[t.name]?.mode && !/GENERATED|VIRTUAL|PERSISTENT|STORED/i.test(t.extra)) {
      const tf = [];
      if (t.class === 'date' && t.nullable && s.class === 'date') tf.push('zero_date_null');
      tr.map[t.name] = { mode: 'column', sources: [s.name], separator: ' ', constant: '', transforms: tf };
      n++;
    }
  });
  renderMapping();
  if (n) toast(L(`${n} kolom dipetakan otomatis berdasarkan nama.`, `Auto-mapped ${n} column(s) by name.`));
}

$('tr-automap').onclick = autoMap;
$('tr-clear').onclick = () => {
  tr.map = {};
  tr.savedId = null;
  tr.savedBase = '';
  $('tr-saved').value = '';
  syncCombo($('tr-saved'));
  renderMapping();
};
function trApplyMapFilter() {
  const qv = $('tr-map-filter').value.toLowerCase().trim();
  const mode = tr.mapFilter || 'all';
  $$('#tr-mapping tr').forEach((row) => {
    const matchText = !qv || row.dataset.name.toLowerCase().includes(qv);
    let matchChip = true;
    if (mode === 'req') matchChip = row.classList.contains('required') && row.classList.contains('unmapped');
    else if (mode === 'mapped') matchChip = !row.classList.contains('unmapped');
    else if (mode === 'issues') matchChip = row.classList.contains('has-error') || row.classList.contains('has-issue');
    row.hidden = !(matchText && matchChip);
  });
}
$('tr-map-filter').addEventListener('input', trApplyMapFilter);
$('tr-map-chips').addEventListener('click', (e) => {
  const b = e.target.closest('[data-mfilter]');
  if (!b) return;
  tr.mapFilter = b.dataset.mfilter;
  $$('#tr-map-chips .tr-chip').forEach((x) => x.classList.toggle('active', x === b));
  trApplyMapFilter();
});

function srcOptions(selected, placeholder = null) {
  placeholder = placeholder ?? L('— pilih kolom —', '— select column —');
  return `<option value="">${placeholder}</option>` + tr.srcCols.map((c) =>
    `<option value="${esc(c.name)}" ${c.name === selected ? 'selected' : ''}>${esc(c.name)}  (${esc(c.col_type)})</option>`).join('');
}
/* ---- Lookup: kunci lama → id/nilai dari tabel lain (DB asal atau tujuan), maks 2 langkah ---- */
const lkStep = (side = 'tgt', table = '', n = 1) => ({ side, table, match_cols: Array(n).fill(''), result_col: side === 'tgt' ? 'id' : '' });

function lkNormalize(m) {
  if (!Array.isArray(m.lookup) || !m.lookup.length) m.lookup = [lkStep()];
  const s0 = m.lookup[0];
  s0.match_cols = Array.from({ length: Math.max(1, m.sources.length) }, (_, i) => s0.match_cols?.[i] || '');
  if (s0.side === 'tgt') m.lookup = [s0];
  if (m.lookup[1]) { m.lookup = m.lookup.slice(0, 2); m.lookup[1].match_cols = [m.lookup[1].match_cols?.[0] || '']; }
  m.match_mode ||= 'loose';
  m.on_missing ||= 'error';
}

/** Saran gaya Laravel untuk kolom `kota_id`: langkah di DB tujuan ke tabel `kota`/`kotas`, ambil `id`; kolom asal bernama `kota` bila ada. */
function lkSuggest(m, target) {
  const base = target.toLowerCase().replace(/_id$/, '');
  if (base === target.toLowerCase()) return;
  const table = [base, base + 's', base + 'es'].map((c) => tr.lkTables.tgt.find((t) => t.toLowerCase() === c)).find(Boolean);
  if (table) m.lookup = [lkStep('tgt', table)];
  const src = tr.srcCols.find((c) => c.name.toLowerCase() === base);
  if (src && !m.sources.length) m.sources = [src.name];
}

async function lkLoadCols(side, table) {
  const k = `${side}|${table}`;
  if (tr.lkLoading.has(k)) return;
  tr.lkLoading.add(k);
  try {
    tr.lkCols[k] = await getCols($(`tr-${side}`).value, $(`tr-${side}-db`).value, table);
    renderMapping();
  } catch (e) { fail(e); } finally { tr.lkLoading.delete(k); }
}

function lkCell(m, idx, t) {
  lkNormalize(m);
  if (m.empty_as_null === undefined) m.empty_as_null = !!t.nullable;
  const a = `data-i="${idx}"`;
  const chips = `<div class="chips"><span class="hint">${esc(L('Kolom asal', 'Source column(s)'))}</span>${m.sources.map((s, j) => `<span class="chip"><span class="ord">${j + 1}.</span>${esc(s)}<button ${a} data-k="rm" data-j="${j}" title="${esc(tt('common.delete', null, 'Hapus'))}">✕</button></span>`).join('')}
    <select ${a} data-k="add" style="max-width:170px">${srcOptions('', m.sources.length ? L('+ kunci gabungan', '+ composite key') : L('+ pilih kolom asal', '+ select source column'))}</select></div>`;
  const steps = m.lookup.map((s, j) => {
    const cols = s.table ? tr.lkCols[`${s.side}|${s.table}`] : null;
    if (s.table && !cols) lkLoadCols(s.side, s.table);
    if (cols) {
      const has = (c) => cols.some((x) => x.name === c);
      s.match_cols = s.match_cols.map((c) => (has(c) ? c : ''));
      if (s.result_col && !has(s.result_col)) s.result_col = '';
    }
    const colOpts = (sel, ph) => `<option value="">${ph}</option>` + (cols || []).map((c) => `<option value="${esc(c.name)}" ${c.name === sel ? 'selected' : ''}>${esc(c.name)}</option>`).join('');
    const tables = tr.lkTables[s.side] || [];
    const from = j === 0 ? (m.sources.length ? m.sources.join(' + ') : L('kolom asal', 'source column')) : L('hasil langkah 1', 'step 1 output');
    const d = `${a} data-j="${j}"`;
    return `<div class="lk-step">
      <span class="badge">${j + 1}</span>
      <select ${d} data-k="lk-side" title="${esc(L('Database tempat tabel pencarian berada', 'Database containing lookup table'))}">
        <option value="src" ${s.side === 'src' ? 'selected' : ''}>${esc(L('DB asal', 'Source DB'))}</option>
        <option value="tgt" ${s.side === 'tgt' ? 'selected' : ''}>${esc(L('DB tujuan', 'Target DB'))}</option></select>
      <select ${d} data-k="lk-table"><option value="">${esc(L('— tabel —', '— table —'))}</option>${tables.map((n) => `<option value="${esc(n)}" ${n === s.table ? 'selected' : ''}>${esc(n)}</option>`).join('')}</select>
      <span class="hint">${esc(L(`cocokkan ${from} dengan`, `match ${from} with`))}</span>
      ${s.match_cols.map((c, ci) => `<select ${d} data-k="lk-mcol" data-c="${ci}">${colOpts(c, s.table ? L('— kolom —', '— column —') : L('(pilih tabel)', '(pick table)'))}</select>`).join('<span class="hint">+</span>')}
      <span class="hint">${esc(L('→ ambil', '→ return'))}</span>
      <select ${d} data-k="lk-result">${colOpts(s.result_col, L('— kolom hasil —', '— result column —'))}</select>
      ${j === 1 ? `<button class="btn small ghost" ${a} data-k="lk-rmstep" title="${esc(L('Hapus langkah 2', 'Remove step 2'))}">✕</button>` : ''}
    </div>`;
  }).join('');
  const canAdd = m.lookup.length === 1 && m.lookup[0].side === 'src';
  return `<div class="lk">${chips}${steps}
    ${canAdd ? `<button class="btn small ghost" ${a} data-k="lk-addstep">${esc(L('+ langkah 2 (mis. cari id di DB tujuan)', '+ step 2 (e.g. resolve id in target DB)'))}</button>` : ''}
    <div class="inline lk-opts">
      <span class="hint">${esc(L('Pencocokan', 'Matching'))}</span>
      <select ${a} data-k="lk-match">
        <option value="loose" ${m.match_mode !== 'exact' ? 'selected' : ''}>${esc(L('Abaikan spasi tepi & huruf besar/kecil', 'Ignore whitespace & case'))}</option>
        <option value="exact" ${m.match_mode === 'exact' ? 'selected' : ''}>${esc(L('Persis', 'Exact'))}</option></select>
      <label class="check small" title="${esc(L('Teks kosong/spasi di kolom asal dianggap NULL (tidak dicari). Nilai lain yang tidak ketemu tetap mengikuti pilihan di sebelahnya.', 'Empty/blank source values become NULL (skipped). Unmatched non-empty values follow the fallback rule.'))}"><input type="checkbox" ${a} data-k="lk-empty" ${m.empty_as_null ? 'checked' : ''}> ${esc(L('Nilai kosong → NULL', 'Empty → NULL'))}</label>
      <span class="hint">${esc(L('Bila tidak ketemu', 'When missing'))}</span>
      <select ${a} data-k="lk-missing">
        <option value="error" ${m.on_missing !== 'null' ? 'selected' : ''}>${esc(L('Blokir transfer', 'Block transfer'))}</option>
        <option value="null" ${m.on_missing === 'null' ? 'selected' : ''} ${t.nullable ? '' : `disabled title="${esc(L('Kolom tujuan NOT NULL', 'Target column is NOT NULL'))}"`}>${esc(L('Isi NULL', 'Set NULL'))}</option></select>
    </div></div>`;
}

/* ---- Ganti nilai: kode lama → nilai baru tanpa tabel acuan (mis. kode agama → 'islam') ---- */
const enumMembers = (ct) => {
  const m = /^enum\((.*)\)$/i.exec(ct || '');
  return m ? [...m[1].matchAll(/'((?:[^']|'')*)'/g)].map((x) => x[1].replace(/''/g, "'")) : null;
};

function vmCell(m, idx, t) {
  m.value_map ||= [];
  if (m.empty_as_null === undefined) m.empty_as_null = !!t.nullable;
  m.match_mode ||= 'loose';
  m.on_missing ||= 'error';
  const a = `data-i="${idx}"`;
  const counts = tr.vmCounts[t.name] || {};
  const members = enumMembers(t.col_type);
  const rows = m.value_map.map((e, j) => {
    const d = `${a} data-j="${j}"`;
    const c = counts[e.from];
    return `<div class="vm-row">
      <input class="vm-from mono" ${d} data-k="vm-from" value="${esc(e.from)}" placeholder="${esc(L('nilai asal', 'source value'))}" title="${e.from === '' ? esc(L('Nilai kosong', 'Empty string')) : ''}">
      <span class="hint">→</span>
      <input class="vm-to mono ${e.to === '' ? 'vm-empty' : ''}" ${d} data-k="vm-to" value="${esc(e.to ?? '')}" ${e.to === null ? 'disabled' : ''} placeholder="${e.to === null ? 'NULL' : esc(L('nilai tujuan', 'target value'))}" ${members ? `list="vm-dl-${idx}"` : ''}>
      <label class="check small"><input type="checkbox" ${d} data-k="vm-null" ${e.to === null ? 'checked' : ''}> NULL</label>
      <span class="vm-count">${c != null ? `${fmt(c)} ${L('baris', 'rows')}` : ''}</span>
      <button class="btn small ghost" ${d} data-k="vm-rm" title="${esc(L('Hapus baris', 'Remove row'))}">✕</button></div>`;
  }).join('');
  return `<div class="lk">
    <div class="inline"><span class="hint">${esc(L('Kolom asal', 'Source column'))}</span>
      <select ${a} data-k="vm-src">${srcOptions(m.sources[0])}</select>
      <button class="btn small" ${a} data-k="vm-fetch" title="${esc(L('Daftar nilai yang dipakai di tabel asal beserta jumlah barisnya', 'Fetch distinct source values and row counts'))}">${esc(L('Ambil nilai dari data', 'Fetch distinct values'))}</button></div>
    ${members ? `<datalist id="vm-dl-${idx}">${members.map((x) => `<option value="${esc(x)}"></option>`).join('')}</datalist>` : ''}
    <div class="vm-rows">${rows || `<span class="muted small">${esc(L('Belum ada pasangan nilai. Klik “Ambil nilai dari data” atau “+ baris”.', 'No value pairs yet. Click “Fetch distinct values” or “+ row”.'))}</span>`}</div>
    <div><button class="btn small ghost" ${a} data-k="vm-add">${esc(L('+ baris', '+ row'))}</button></div>
    <div class="inline lk-opts">
      <span class="hint">${esc(L('Pencocokan', 'Matching'))}</span>
      <select ${a} data-k="vm-match">
        <option value="loose" ${m.match_mode !== 'exact' ? 'selected' : ''}>${esc(L('Abaikan spasi tepi & huruf besar/kecil', 'Ignore whitespace & case'))}</option>
        <option value="exact" ${m.match_mode === 'exact' ? 'selected' : ''}>${esc(L('Persis', 'Exact'))}</option></select>
      <label class="check small" title="${esc(L('Teks kosong/spasi di kolom asal menjadi NULL tanpa perlu didaftarkan.', 'Empty/blank text becomes NULL automatically without registering a mapping.'))}"><input type="checkbox" ${a} data-k="vm-empty-null" ${m.empty_as_null ? 'checked' : ''} ${t.nullable ? '' : `disabled title="${esc(L('Kolom tujuan NOT NULL', 'Target column is NOT NULL'))}"`}> ${esc(L('Nilai kosong → NULL', 'Empty → NULL'))}</label>
      <span class="hint">${esc(L('Nilai tak terdaftar', 'Unmapped values'))}</span>
      <select ${a} data-k="vm-missing">
        <option value="error" ${m.on_missing === 'error' ? 'selected' : ''}>${esc(L('Blokir transfer', 'Block transfer'))}</option>
        <option value="null" ${m.on_missing === 'null' ? 'selected' : ''} ${t.nullable ? '' : `disabled title="${esc(L('Kolom tujuan NOT NULL', 'Target column is NOT NULL'))}"`}>${esc(L('Isi NULL', 'Set NULL'))}</option>
        <option value="keep" ${m.on_missing === 'keep' ? 'selected' : ''}>${esc(L('Biarkan apa adanya', 'Keep as-is'))}</option></select>
    </div></div>`;
}

async function vmFetch(m, name) {
  if (!m.sources[0]) throw L('Pilih kolom asal dulu.', 'Select a source column first.');
  let table = $('tr-src-table').value, column = m.sources[0];
  if (column.includes('.')) {
    const [alias, bare] = column.split('.', 2);
    const j = tr.joins.find((x) => x.alias === alias && x.table);
    if (j) { table = j.table; column = bare; }
  }
  const r = await api('distinct_values', {
    connId: $('tr-src').value, dbName: $('tr-src-db').value, table, column, limit: 200,
  });
  // Pencocokan longgar menganggap 'K' dan 'k ' sama (backend menolak keduanya terdaftar): gabungkan jadi satu baris.
  const norm = (v) => (m.match_mode === 'exact' ? v : v.trim().toLowerCase());
  const byKey = new Map(m.value_map.map((e) => [norm(e.from), e]));
  const counts = {};
  let nulls = 0, merged = 0;
  for (const v of r.values) {
    if (v.value == null) { nulls = v.count; continue; }
    if (m.empty_as_null && v.value.trim() === '') { nulls += v.count; continue; }
    let e = byKey.get(norm(v.value));
    if (e) { if (e.from !== v.value && counts[e.from] != null) merged++; }
    else { e = { from: v.value, to: '' }; m.value_map.push(e); byKey.set(norm(v.value), e); }
    counts[e.from] = (counts[e.from] || 0) + v.count;
  }
  tr.vmCounts[name] = counts;
  renderMapping();
  toast(L(
    `${fmt(m.value_map.length)} nilai diambil${nulls ? ` (+ ${fmt(nulls)} baris NULL/kosong, tidak perlu dipetakan)` : ''}${merged ? `; ${fmt(merged)} nilai digabung karena hanya beda spasi/huruf` : ''}. Isi nilai tujuan tiap baris.`,
    `Fetched ${fmt(m.value_map.length)} values${nulls ? ` (+ ${fmt(nulls)} NULL/empty rows, skipped)` : ''}${merged ? `; merged ${fmt(merged)} case/space variants` : ''}. Fill in target values.`
  ));
  if (r.truncated) toast(L('Ada lebih dari 200 nilai berbeda — hanya 200 teratas yang ditampilkan.', 'More than 200 distinct values — showing top 200 only.'), 'err');
}

/** Pemetaan ganti nilai yang masih berisi nilai tujuan kosong (belum diisi) tidak boleh dijalankan diam-diam. */
function vmCheck() {
  for (const [target, m] of Object.entries(tr.map)) {
    if (m.mode === 'expr') {
      if (!(m.expr || '').trim()) throw L(`Kolom ${target}: ekspresi SQL belum diisi.`, `Column ${target}: SQL expression is empty.`);
      continue;
    }
    if (m.mode === 'firstfilled') {
      if (m.ff_labels && (m.value_map || []).some((x) => x.to === '')) throw L(`Kolom ${target}: label untuk kolom asal "${m.value_map.find((x) => x.to === '').from}" belum diisi.`, `Column ${target}: label for source column "${m.value_map.find((x) => x.to === '').from}" is empty.`);
      continue;
    }
    if (m.mode !== 'valuemap') continue;
    const e = m.value_map.find((x) => x.to === '');
    if (e) throw L(`Kolom ${target}: nilai tujuan untuk "${e.from === '' ? '(kosong)' : e.from}" belum diisi. Isi nilainya, atau centang NULL.`, `Column ${target}: target value for "${e.from === '' ? '(empty)' : e.from}" is empty. Enter a value or check NULL.`);
  }
}

/* ---- Pilih kolom terisi pertama: mis. tgk/tgp/tph → exit_type (label) + exit_date (nilai) ---- */
/** Susun ulang label agar tepat satu per kolom asal (hanya saat keluaran = label). */
function ffSync(m) {
  if (!m.ff_labels) { m.value_map = []; return; }
  const old = new Map((m.value_map || []).map((e) => [e.from, e.to]));
  m.value_map = m.sources.map((c) => ({ from: c, to: old.get(c) ?? '' }));
}

function ffCell(m, idx, t) {
  m.on_conflict ||= 'error';
  m.ff_labels ??= (m.value_map || []).length > 0;
  ffSync(m);
  const a = `data-i="${idx}"`;
  const members = enumMembers(t.col_type);
  const rows = m.sources.map((c, j) => {
    const d = `${a} data-j="${j}"`;
    const lbl = m.ff_labels ? m.value_map[j].to : null;
    return `<div class="vm-row">
      <span class="badge">${j + 1}</span><span class="mono ff-col">${esc(c)}</span>
      ${m.ff_labels ? `<span class="hint">→ label</span><input class="vm-to mono ${lbl === '' ? 'vm-empty' : ''}" ${d} data-k="ff-label" value="${esc(lbl)}" placeholder="${esc(L('mis. resigned', 'e.g. resigned'))}" ${members ? `list="vm-dl-${idx}"` : ''}>` : ''}
      <button class="btn small ghost" ${d} data-k="ff-up" title="${esc(L('Naikkan prioritas', 'Move up'))}" ${j === 0 ? 'disabled' : ''}>▲</button>
      <button class="btn small ghost" ${d} data-k="ff-rm" title="${esc(L('Hapus kolom', 'Remove column'))}">✕</button></div>`;
  }).join('');
  return `<div class="lk">
    <div class="inline"><span class="hint">${esc(L('Hasil', 'Output'))}</span>
      <select ${a} data-k="ff-out">
        <option value="value" ${!m.ff_labels ? 'selected' : ''}>${esc(L('Nilai kolom yang terisi (mis. tanggal)', 'Value of filled column (e.g. date)'))}</option>
        <option value="label" ${m.ff_labels ? 'selected' : ''}>${esc(L('Label kolom yang terisi (mis. jenis keluar)', 'Label of filled column (e.g. exit type)'))}</option></select></div>
    ${members ? `<datalist id="vm-dl-${idx}">${members.map((x) => `<option value="${esc(x)}"></option>`).join('')}</datalist>` : ''}
    <div class="vm-rows">${rows || `<span class="muted small">${esc(L('Pilih kolom asal berurutan; yang pertama terisi menang.', 'Add source columns in priority order; first populated wins.'))}</span>`}</div>
    <div class="inline"><select ${a} data-k="ff-add" style="max-width:220px">${srcOptions('', L('+ tambah kolom asal', '+ add source column'))}</select>
      <span class="hint">${esc(L('Urutan = prioritas. Dianggap kosong: NULL, teks kosong/spasi, tanggal 0000-00-00.', 'Order = priority. Considered empty: NULL, blanks, 0000-00-00.'))}</span></div>
    <div class="inline lk-opts"><span class="hint">${esc(L('Bila lebih dari satu terisi', 'If multiple filled'))}</span>
      <select ${a} data-k="ff-conflict">
        <option value="error" ${m.on_conflict !== 'first' ? 'selected' : ''}>${esc(L('Blokir transfer', 'Block transfer'))}</option>
        <option value="first" ${m.on_conflict === 'first' ? 'selected' : ''}>${esc(L('Pakai yang pertama', 'Use first'))}</option></select></div>
    ${(m.conflict_rules || []).length ? `<div class="chips"><span class="hint">${esc(L('Diakui saat bentrok', 'Conflict overrides'))}</span>${m.conflict_rules.map((r, j) => `<span class="chip">${esc(r.cols.join(' + '))} → <b>${esc(r.pick)}</b><button ${a} data-k="ff-rmrule" data-j="${j}" title="${esc(L('Hapus aturan', 'Remove rule'))}">✕</button></span>`).join('')}</div>` : ''}
    <span class="hint">${esc(L('Kombinasi yang bentrok dan pilihan kolom yang diakui muncul di hasil Validasi Penuh.', 'Conflicting combinations appear for resolution during Full Validation.'))}</span></div>`;
}

/** Kolom tujuan lain bermode sama dengan kolom asal yang sama (mis. exit_type & exit_date): pengaturan bentrok disamakan. */
const ffKey = (m) => [...m.sources].sort().join(',');
function ffShare(m, apply) {
  for (const o of Object.values(tr.map)) if (o.mode === 'firstfilled' && ffKey(o) === ffKey(m)) apply(o);
}
function ffSetRule(sources, cols, pick) {
  const key = (c) => [...c].sort().join(',');
  ffShare({ sources }, (o) => {
    o.conflict_rules = (o.conflict_rules || []).filter((r) => key(r.cols) !== key(cols));
    if (pick) o.conflict_rules.push({ cols: [...cols], pick });
  });
}

/** Kelompokkan bentrok per (kolom asal, kombinasi): exit_type & exit_date berbagi satu keputusan. */
function ffGroups(r) {
  const seen = new Map();
  for (const c of r.ff_conflicts || []) {
    const k = [...c.sources].sort().join(',') + '|' + c.cols.join(',');
    const e = seen.get(k) || { ...c, targets: [] };
    e.targets.push(c.target);
    seen.set(k, e);
  }
  return [...seen.values()];
}

function ffConflictsView(r) {
  const groups = ffGroups(r);
  if (!groups.length) return '';
  return `<h3>${esc(L('Baris dengan lebih dari satu kolom terisi', 'Rows with multiple columns filled'))}</h3>
    <p class="hint">${esc(L('Pilih kolom yang diakui untuk tiap kombinasi. Pilihan berlaku untuk semua kolom tujuan dengan kolom asal yang sama; lalu jalankan Validasi Penuh lagi.', 'Pick which column takes precedence per combination. Applies across all target columns sharing these sources, then re-run Full Validation.'))}</p>
    <div class="table-wrap"><table>
      <thead><tr><th>${esc(L('Kolom terisi bersamaan', 'Conflicting columns'))}</th><th>${esc(L('Baris', 'Rows'))}</th><th>${esc(L('Kolom tujuan', 'Target column(s)'))}</th><th>${esc(L('Akui kolom', 'Pick column'))}</th><th>${esc(L('Contoh baris', 'Sample rows'))}</th></tr></thead>
      <tbody>${groups.map((c, j) => `<tr>
        <td class="mono">${esc(c.cols.join(' + '))}</td>
        <td class="num">${fmt(c.rows)}</td>
        <td class="mono small">${esc(c.targets.join(', '))}</td>
        <td><select class="ff-pick" data-c="${j}">
          <option value="" ${c.pick ? '' : 'selected'}>${esc(L('— belum dipilih —', '— not chosen —'))}</option>
          ${c.cols.map((x) => `<option value="${esc(x)}" ${c.pick === x ? 'selected' : ''}>${esc(x)}</option>`).join('')}</select></td>
        <td class="small"><details><summary>${fmt(c.examples.length)} ${esc(L('contoh', 'samples'))}${c.rows > c.examples.length ? ` ${esc(L('dari', 'of'))} ${fmt(c.rows)}` : ''}</summary>
          <div class="mono">${c.examples.map((x) => esc(x)).join('<br>')}</div></details></td></tr>`).join('')}</tbody>
    </table></div>`;
}

function ffBindConflicts(r) {
  const groups = ffGroups(r);
  $$('#tr-result select.ff-pick').forEach((sel) => sel.addEventListener('change', () => {
    const c = groups[Number(sel.dataset.c)];
    ffSetRule(c.sources, c.cols, sel.value);
    renderMapping();
    toast(sel.value ? L(`${c.cols.join(' + ')} → diakui ${sel.value}. Jalankan Validasi Penuh lagi.`, `${c.cols.join(' + ')} → picked ${sel.value}. Re-run Full Validation.`) : L('Pilihan dihapus.', 'Choice cleared.'));
  }));
}

const isRequired = (t) => !t.nullable && t.default == null && !/auto_increment/i.test(t.extra) && !/GENERATED|VIRTUAL|PERSISTENT|STORED/i.test(t.extra);
const trSrcMysql = () => isMysqlFamily(connById($('tr-src')?.value));
const qIdent = (s) => trSrcMysql() ? '`' + String(s ?? '').replace(/`/g, '``') + '`' : '"' + String(s ?? '').replace(/"/g, '""') + '"';
const sqlCol = (name) => {
  const s = String(name ?? '');
  const dot = s.indexOf('.');
  if (dot > 0) return `${qIdent(s.slice(0, dot))}.${qIdent(s.slice(dot + 1))}`;
  return tr.joins.some((j) => j.table && j.alias) ? `${qIdent('s')}.${qIdent(s)}` : qIdent(s);
};
const sqlLit = (val) => trSrcMysql()
  ? "'" + String(val ?? '').replace(/\\/g, '\\\\').replace(/'/g, "''") + "'"
  : "'" + String(val ?? '').replace(/'/g, "''") + "'";

function exprCell(m, idx) {
  const a = `data-i="${idx}"`;
  return `<div class="expr-box">
    <textarea class="mono expr-input" ${a} data-k="expr" rows="2" placeholder="${esc(L("COALESCE(NULLIF(tg2, '0000-00-00'), tgl) atau CASE WHEN ckd = 'Y' THEN 1 ELSE 0 END", "COALESCE(NULLIF(dt2, '0000-00-00'), dt) or CASE WHEN flag = 'Y' THEN 1 ELSE 0 END"))}">${esc(m.expr || '')}</textarea>
    <div class="inline">
      <select ${a} data-k="expr-ins" style="max-width:190px">${srcOptions('', L('+ sisipkan kolom', '+ insert column'))}</select>
      <span class="hint">${esc(L('Boleh memakai kolom sumber lain & fungsi SQL.', 'Can reference any source column & SQL functions.'))}</span>
    </div>
  </div>`;
}

function renderMapping() {
  invalidatePreflight();
  saveMap();
  const body = $('tr-mapping');
  let mapped = 0, missing = 0;
  body.innerHTML = tr.tgtCols.map((t, idx) => {
    const m = tr.map[t.name] || { mode: '', sources: [], separator: ' ', constant: '', transforms: [] };
    const isMapped = !!m.mode;
    const required = isRequired(t);
    if (isMapped) mapped++; else if (required) missing++;
    const generated = /GENERATED|VIRTUAL|PERSISTENT|STORED/i.test(t.extra);
    const badges = [
      t.key === 'PRI' ? '<span class="badge acc">PK</span>' : '',
      /auto_increment/i.test(t.extra) ? '<span class="badge">AUTO</span>' : '',
      generated ? '<span class="badge">GENERATED</span>' : '',
      required ? `<span class="badge err">${esc(L('WAJIB', 'REQUIRED'))}</span>` : !t.nullable ? '<span class="badge">NOT NULL</span>' : '',
    ].join(' ');
    let srcCell;
    if (generated) srcCell = `<span class="muted small">${esc(L('dihitung otomatis oleh server', 'generated automatically by server'))}</span>`;
    else if (m.mode === 'column') srcCell = `<select data-i="${idx}" data-k="src1">${srcOptions(m.sources[0])}</select>`;
    else if (m.mode === 'concat') {
      srcCell = `<div class="chips">${m.sources.map((s, j) => `<span class="chip"><span class="ord">${j + 1}.</span>${esc(s)}<button data-i="${idx}" data-k="rm" data-j="${j}" title="${esc(tt('common.delete', null, 'Hapus'))}">✕</button></span>`).join('')}
        <select data-i="${idx}" data-k="add" style="max-width:170px">${srcOptions('', L('+ tambah kolom', '+ add column'))}</select></div>
        <div class="inline" style="margin-top:4px"><span class="hint">${esc(L('Pemisah', 'Separator'))}</span><input class="sep" data-i="${idx}" data-k="sep" value="${esc(m.separator)}" placeholder="${esc(L('(tanpa)', '(none)'))}"><span class="hint">${esc(L('mis. spasi, koma, " - "', 'e.g. space, comma, " - "'))}</span></div>`;
    } else if (m.mode === 'constant') srcCell = `<input data-i="${idx}" data-k="const" value="${esc(m.constant)}" placeholder="${esc(L('nilai yang sama untuk semua baris', 'same value for all rows'))}">`;
    else if (m.mode === 'null') srcCell = '<span class="muted">NULL</span>';
    else if (m.mode === 'expr') srcCell = exprCell(m, idx);
    else if (m.mode === 'lookup') srcCell = lkCell(m, idx, t);
    else if (m.mode === 'valuemap') srcCell = vmCell(m, idx, t);
    else if (m.mode === 'firstfilled') srcCell = ffCell(m, idx, t);
    else srcCell = `<span class="muted small">${esc(required ? L('⚠ wajib diisi — pilih sumber data', '⚠ required — choose a source') : L('tidak diisi (pakai default kolom)', 'skipped (uses column default)'))}</span>`;
    // Nilai yang lebih panjang dari kolom tujuan → NULL / potong sesuai kapasitas kolom.
    const tfList = m.transforms || [];
    const isTrunc = m.on_overflow === 'truncate' || tfList.includes('truncate_len');
    const ovCan = isMapped && m.mode !== 'null' && m.mode !== 'lookup' && ['str', 'bin'].includes(t.class) && t.max_len;
    const ovCell = ovCan
      ? (t.nullable
        ? `<label class="check small" title="${esc(L(`Nilai yang lebih panjang dari ${t.max_len} karakter diisi NULL (tidak dipotong) dan dicatat sebagai peringatan dengan contoh barisnya.`, `Values longer than ${t.max_len} chars become NULL (not truncated) and are logged as warnings.`))}"><input type="checkbox" data-i="${idx}" data-k="overflow" ${m.on_overflow === 'null' ? 'checked' : ''}> ${esc(L(`> ${t.max_len} karakter → NULL`, `> ${t.max_len} chars → NULL`))}</label>`
        : '')
        + `<label class="check small" title="${esc(L(`Nilai yang lebih panjang dari ${t.max_len} karakter dipotong menjadi ${t.max_len} karakter dan dicatat sebagai peringatan dengan contoh barisnya.`, `Values longer than ${t.max_len} chars are truncated to ${t.max_len} chars and logged as warnings.`))}"><input type="checkbox" data-i="${idx}" data-k="overflow-trunc" ${isTrunc ? 'checked' : ''}> ${esc(L(`> ${t.max_len} karakter → potong (${t.max_len})`, `> ${t.max_len} chars → truncate (${t.max_len})`))}</label>`
      : '';
    const tfCount = tfList.filter((x) => x !== 'truncate_len').length + (isTrunc ? 1 : 0);
    const tfCell = isMapped && m.mode !== 'null' && m.mode !== 'valuemap' && m.mode !== 'firstfilled' ? `<details class="tf"><summary>${tfCount ? tfCount + L(' aktif', ' active') : L('+ tambah', '+ add')} ▾</summary>
      ${getTransforms().filter(([k]) => k !== 'truncate_len' || ovCan).map(([k, l]) => `<label class="check"><input type="checkbox" data-i="${idx}" data-k="tf" value="${k}" ${tfList.includes(k) || (k === 'truncate_len' && isTrunc) ? 'checked' : ''}> ${esc(l)}</label>`).join('')}</details>` : '';
    const iss = tr.issueCols[t.name];
    const issCls = iss === 'error' ? 'has-error' : iss === 'warn' ? 'has-issue' : '';
    return `<tr class="${isMapped ? '' : 'unmapped'} ${required ? 'required' : ''} ${issCls}" data-name="${esc(t.name)}">
      <td><div class="colname">${esc(t.name)}</div><div class="coltype">${esc(t.col_type)}</div><div>${badges}</div></td>
      <td>${generated ? '' : `<select data-i="${idx}" data-k="mode">
        <option value="" ${!m.mode ? 'selected' : ''}>${esc(L('Lewati', 'Skip'))}</option>
        <option value="column" ${m.mode === 'column' ? 'selected' : ''}>${esc(L('1 kolom', '1 column'))}</option>
        <option value="concat" ${m.mode === 'concat' ? 'selected' : ''}>${esc(L('Gabung multi-kolom', 'Concat columns'))}</option>
        <option value="constant" ${m.mode === 'constant' ? 'selected' : ''}>${esc(L('Nilai tetap', 'Constant'))}</option>
        <option value="null" ${m.mode === 'null' ? 'selected' : ''}>NULL</option>
        <option value="expr" ${m.mode === 'expr' ? 'selected' : ''}>${esc(L('Ekspresi SQL', 'SQL expression'))}</option>
        <option value="lookup" ${m.mode === 'lookup' ? 'selected' : ''}>${esc(L('Lookup (cari id/nilai)', 'Lookup (resolve ID/value)'))}</option>
        <option value="valuemap" ${m.mode === 'valuemap' ? 'selected' : ''}>${esc(L('Ganti nilai (kode → nilai)', 'Value map (code → value)'))}</option>
        <option value="firstfilled" ${m.mode === 'firstfilled' ? 'selected' : ''}>${esc(L('Pilih kolom terisi pertama', 'First non-empty column'))}</option>
      </select>`}</td>
      <td>${srcCell}</td>
      <td>${tfCell}${ovCell}${m.if_null != null ? `<span class="chip" title="${esc(L('Nilai pengganti bila hasil pemetaan NULL (atau kosong/0000-00-00 pada kolom tanggal)', 'Fallback value when mapped output is NULL (or empty/0000-00-00 for dates)'))}">${esc(L('∅ bila kosong →', '∅ if empty →'))} <span class="mono">${esc(m.if_null === '' ? "''" : m.if_null)}</span><button data-i="${idx}" data-k="ifnull-off" title="${esc(L('Hapus nilai pengganti', 'Remove fallback'))}">✕</button></span>` : ''}${m.skip_bad ? `<span class="chip skip-chip" title="${esc(L('Baris yang akan gagal di kolom ini tidak dimigrasikan', 'Rows failing on this column are skipped'))}">${esc(L('↷ lewati baris bermasalah', '↷ skip failing rows'))}<button data-i="${idx}" data-k="skip-off" title="${esc(L('Matikan', 'Disable'))}">✕</button></span>` : ''}</td></tr>`;
  }).join('');
  enhanceNames(body, 'select[data-k="src1"]');
  enhanceNames(body, 'select[data-k="add"], select[data-k="ff-add"], select[data-k="vm-src"], select[data-k="expr-ins"]', 190);
  enhanceNames(body, 'select[data-k="lk-table"]', 170);
  enhanceNames(body, 'select[data-k="lk-mcol"], select[data-k="lk-result"]', 150);
  $('tr-map-summary').innerHTML = `<span class="badge ${missing ? 'err' : 'ok'}">${esc(L(`${mapped} dari ${tr.tgtCols.length} kolom dipetakan`, `${mapped} of ${tr.tgtCols.length} columns mapped`))}</span> ${missing ? `<span class="danger-text">${esc(L(`${missing} kolom wajib belum diisi`, `${missing} required column(s) unmapped`))}</span>` : ''}`;
  trUpdateChips(mapped, missing);
  trApplyMapFilter();
  trRenderSticky();
}

$('tr-mapping').addEventListener('change', (e) => {
  const el = e.target, i = el.dataset.i, k = el.dataset.k;
  if (i == null) return;
  const name = tr.tgtCols[i].name;
  const m = tr.map[name] || (tr.map[name] = { mode: '', sources: [], separator: ' ', constant: '', transforms: [] });
  if (k === 'mode') {
    const prev = m.mode;
    m.mode = el.value;
    if (m.mode === 'column') m.sources = m.sources.slice(0, 1);
    if (m.mode === 'concat' && prev !== 'concat' && !m.sources.length) m.sources = [];
    if (m.mode === 'expr' && prev !== 'expr') {
      if (!(m.expr || '').trim() && m.sources?.length) {
        m.expr = prev === 'concat' ? `CONCAT_WS(${sqlLit(m.separator ?? '')}, ${m.sources.map(sqlCol).join(', ')})` : sqlCol(m.sources[0]);
      }
      m.sources = [];
    }
    if (m.mode === 'lookup' && prev !== 'lookup') {
      m.transforms = [];
      m.on_overflow = '';
      m.empty_as_null = !!tr.tgtCols[i].nullable;
      m.lookup = [lkStep()];
      lkSuggest(m, name);
    }
    if (m.mode === 'valuemap' && prev !== 'valuemap') {
      m.transforms = [];
      m.on_overflow = '';
      m.sources = m.sources.slice(0, 1);
      m.value_map = [];
      m.match_mode = 'loose';
      m.on_missing = 'error';
    }
    if (m.mode === 'firstfilled' && prev !== 'firstfilled') {
      m.transforms = [];
      m.on_overflow = '';
      m.conflict_rules = [];
      m.value_map = [];
      m.ff_labels = false;
      m.on_conflict = 'error';
    }
    if (!m.mode) delete tr.map[name];
  } else if (k.startsWith('ff-')) {
    if (k === 'ff-add') { if (el.value && !m.sources.includes(el.value)) { m.sources.push(el.value); m.conflict_rules = []; } }
    else if (k === 'ff-out') m.ff_labels = el.value === 'label';
    else if (k === 'ff-conflict') ffShare(m, (o) => { o.on_conflict = el.value; });
    else if (k === 'ff-label') {
      const e = m.value_map.find((x) => x.from === m.sources[Number(el.dataset.j)]);
      if (e) e.to = el.value;
      saveMap(); invalidatePreflight(); el.classList.toggle('vm-empty', el.value === '');
      return;
    } else return;
    ffSync(m);
  } else if (k.startsWith('vm-')) {
    const j = Number(el.dataset.j);
    if (k === 'vm-src') { m.sources = el.value ? [el.value] : []; delete tr.vmCounts[name]; }
    else if (k === 'vm-from') { m.value_map[j].from = el.value; saveMap(); invalidatePreflight(); return; }
    else if (k === 'vm-to') { m.value_map[j].to = el.value; saveMap(); invalidatePreflight(); el.classList.toggle('vm-empty', el.value === ''); return; }
    else if (k === 'vm-null') m.value_map[j].to = el.checked ? null : '';
    else if (k === 'vm-match') m.match_mode = el.value;
    else if (k === 'vm-missing') m.on_missing = el.value;
    else if (k === 'vm-empty-null') {
      m.empty_as_null = el.checked;
      if (el.checked) m.value_map = m.value_map.filter((e) => e.from.trim() !== '');
    }
    else return;
  } else if (k.startsWith('lk-')) {
    const s = m.lookup?.[Number(el.dataset.j)];
    if (k === 'lk-side') Object.assign(s, lkStep(el.value, '', s.match_cols.length));
    else if (k === 'lk-table') Object.assign(s, { table: el.value, match_cols: s.match_cols.map(() => ''), result_col: s.side === 'tgt' ? 'id' : '' });
    else if (k === 'lk-mcol') s.match_cols[Number(el.dataset.c)] = el.value;
    else if (k === 'lk-result') s.result_col = el.value;
    else if (k === 'lk-match') m.match_mode = el.value;
    else if (k === 'lk-missing') m.on_missing = el.value;
    else if (k === 'lk-empty') m.empty_as_null = el.checked;
  } else if (k === 'overflow') {
    m.on_overflow = el.checked ? 'null' : '';
    if (el.checked) m.transforms = (m.transforms || []).filter((x) => x !== 'truncate_len');
    renderMapping();
    return;
  } else if (k === 'overflow-trunc') {
    m.on_overflow = el.checked ? 'truncate' : '';
    if (!el.checked) m.transforms = (m.transforms || []).filter((x) => x !== 'truncate_len');
    renderMapping();
    return;
  } else if (k === 'expr-ins' && el.value) {
    const ta = el.closest('tr')?.querySelector('textarea[data-k="expr"]');
    const ins = sqlCol(el.value);
    const cur = m.expr || '';
    const a = ta ? ta.selectionStart : cur.length;
    const b = ta ? ta.selectionEnd : cur.length;
    m.expr = cur.slice(0, a) + ins + cur.slice(b);
    renderMapping();
    const ta2 = document.querySelector(`#tr-mapping tr[data-name="${CSS.escape(name)}"] textarea[data-k="expr"]`);
    if (ta2) { ta2.focus(); ta2.setSelectionRange(a + ins.length, a + ins.length); }
    return;
  } else if (k === 'expr') { m.expr = el.value; saveMap(); invalidatePreflight(); return; }
  else if (k === 'src1') m.sources = el.value ? [el.value] : [];
  else if (k === 'add' && el.value) m.sources.push(el.value);
  else if (k === 'sep') { m.separator = el.value; saveMap(); invalidatePreflight(); return; }
  else if (k === 'const') { m.constant = el.value; saveMap(); invalidatePreflight(); return; }
  else if (k === 'tf') {
    m.transforms = (m.transforms || []).filter((x) => x !== el.value);
    if (el.checked) m.transforms.push(el.value);
    if (el.value === 'truncate_len') {
      const wasOpen = !!el.closest('details')?.open;
      m.on_overflow = el.checked ? 'truncate' : (m.on_overflow === 'truncate' ? '' : m.on_overflow);
      renderMapping();
      if (wasOpen) {
        const d = document.querySelector(`#tr-mapping tr[data-name="${CSS.escape(name)}"] details.tf`);
        if (d) d.open = true;
      }
      return;
    }
    saveMap();
    invalidatePreflight();
    const sum = (m.transforms.filter((x) => x !== 'truncate_len').length) + (m.on_overflow === 'truncate' ? 1 : 0);
    el.closest('details').querySelector('summary').textContent = (sum ? sum + L(' aktif', ' active') : L('+ tambah', '+ add')) + ' ▾';
    return;
  }
  renderMapping();
});
$('tr-mapping').addEventListener('input', (e) => {
  const el = e.target;
  if (el.dataset.i == null) return;
  const m = tr.map[tr.tgtCols[el.dataset.i]?.name];
  if (!m) return;
  const k = el.dataset.k;
  if (k === 'ff-label') { const col = m.sources[Number(el.dataset.j)]; const e0 = m.value_map.find((v) => v.from === col); if (e0) e0.to = el.value; }
  else if (k === 'vm-from') m.value_map[Number(el.dataset.j)].from = el.value;
  else if (k === 'vm-to') { m.value_map[Number(el.dataset.j)].to = el.value; el.classList.toggle('vm-empty', el.value === ''); }
  else if (k === 'sep') m.separator = el.value;
  else if (k === 'const') m.constant = el.value;
  else if (k === 'expr') m.expr = el.value;
  else return;
  saveMap();
  invalidatePreflight();
});
$('tr-mapping').addEventListener('click', (e) => {
  const el = e.target;
  const m = el.dataset.i != null ? tr.map[tr.tgtCols[el.dataset.i].name] : null;
  if (!m) return;
  if (el.dataset.k === 'rm') m.sources.splice(Number(el.dataset.j), 1);
  else if (el.dataset.k === 'lk-addstep') m.lookup.push(lkStep('tgt'));
  else if (el.dataset.k === 'lk-rmstep') m.lookup.splice(1, 1);
  else if (el.dataset.k === 'skip-off') m.skip_bad = false;
  else if (el.dataset.k === 'ifnull-off') delete m.if_null;
  else if (el.dataset.k === 'ff-rm') { m.sources.splice(Number(el.dataset.j), 1); m.conflict_rules = []; ffSync(m); }
  else if (el.dataset.k === 'ff-rmrule') { const r = m.conflict_rules[Number(el.dataset.j)]; ffSetRule(m.sources, r.cols, ''); }
  else if (el.dataset.k === 'ff-up') { const j = Number(el.dataset.j); if (j > 0) { [m.sources[j - 1], m.sources[j]] = [m.sources[j], m.sources[j - 1]]; ffSync(m); } }
  else if (el.dataset.k === 'vm-add') m.value_map.push({ from: '', to: '' });
  else if (el.dataset.k === 'vm-rm') m.value_map.splice(Number(el.dataset.j), 1);
  else if (el.dataset.k === 'vm-fetch') { busy(el, () => vmFetch(m, tr.tgtCols[el.dataset.i].name)); return; }
  else return;
  renderMapping();
});
['tr-where', 'tr-mode', 'tr-batch', 'tr-limit', 'tr-atomic', 'tr-truncate'].forEach((id) => $(id).addEventListener('change', () => {
  invalidatePreflight();
  trRenderSavedBar();
}));

function trJoinsPayload() {
  return tr.joins
    .filter((j) => j.table && j.alias)
    .map((j) => ({
      kind: j.kind === 'INNER' ? 'INNER' : 'LEFT',
      table: j.table,
      alias: (j.alias || '').trim(),
      on: (j.on || []).map((p) => ({ left: p.left || '', right: p.right || '' })),
      loose: !!j.loose,
    }));
}

function buildSpec() {
  return {
    src_conn: $('tr-src').value, src_db: $('tr-src-db').value, src_table: $('tr-src-table').value,
    joins: trJoinsPayload(),
    tgt_conn: $('tr-tgt').value, tgt_db: $('tr-tgt-db').value, tgt_table: $('tr-tgt-table').value,
    where_clause: $('tr-where').value.trim(),
    write_mode: $('tr-mode').value,
    truncate_first: $('tr-truncate').checked,
    confirm_overwrite: false,
    atomic: $('tr-atomic').checked,
    batch_size: Math.min(5000, Math.max(1, Number($('tr-batch').value) || 1000)),
    limit: Math.max(0, Number($('tr-limit').value) || 0),
    mappings: Object.entries(tr.map).filter(([, m]) => m.mode).map(([target, m]) => ({ target, ...m })),
  };
}

function trSavedPayload(id, name) {
  const s = buildSpec();
  return {
    id, name,
    src_conn: s.src_conn, src_db: s.src_db, src_table: s.src_table,
    joins: s.joins,
    tgt_conn: s.tgt_conn, tgt_db: s.tgt_db, tgt_table: s.tgt_table,
    where_clause: s.where_clause,
    write_mode: s.write_mode,
    truncate_first: s.truncate_first,
    atomic: s.atomic,
    batch_size: s.batch_size,
    limit: s.limit,
    mappings: s.mappings,
  };
}

function trSnap(p) {
  if (!p) return '';
  return JSON.stringify({
    src_db: p.src_db || '', src_table: p.src_table || '',
    joins: (p.joins || []).map((j) => ({
      kind: j.kind || 'LEFT', table: j.table || '', alias: j.alias || '',
      on: (j.on || []).map((o) => ({ left: o.left || '', right: o.right || '' })), loose: !!j.loose,
    })),
    tgt_db: p.tgt_db || '', tgt_table: p.tgt_table || '',
    where_clause: (p.where_clause || '').trim(),
    write_mode: p.write_mode || 'insert',
    truncate_first: !!p.truncate_first,
    atomic: p.atomic !== false,
    batch_size: Number(p.batch_size) || 1000,
    limit: Number(p.limit) || 0,
    mappings: (p.mappings || []).map((m) => ({
      target: m.target || '',
      mode: m.mode || '',
      sources: m.sources || [],
      separator: m.separator || '',
      constant: m.constant || '',
      expr: (m.expr || '').trim(),
      transforms: m.transforms || [],
      lookup: m.lookup || [],
      value_map: m.value_map || [],
      match_mode: m.match_mode || '',
      on_missing: m.on_missing || '',
      on_conflict: m.on_conflict || '',
      empty_as_null: !!m.empty_as_null,
      conflict_rules: m.conflict_rules || [],
      on_overflow: m.on_overflow || '',
      skip_bad: !!m.skip_bad,
      if_null: m.if_null ?? null,
    })),
  });
}

function trRenderSavedBar() {
  const cur = tr.saved.find((x) => x.id === tr.savedId);
  const selectedId = $('tr-saved').value;
  const ready = Boolean($('tr-src-table').value && $('tr-tgt-table').value);
  const hasMapped = Object.values(tr.map).some((m) => m?.mode);
  $('tr-saved-title').textContent = cur ? `— ${cur.name}` : '';
  const dirty = cur ? trSnap(trSavedPayload(cur.id, cur.name)) !== tr.savedBase : false;
  $('tr-saved-dirty').classList.toggle('on', dirty);
  $('tr-save').disabled = !ready || !hasMapped;
  $('tr-st-save').disabled = !ready || !hasMapped;
  $('tr-save-as').hidden = !cur;
  $('tr-save-as').disabled = !ready || !hasMapped;
  $('tr-saved-del').disabled = !selectedId;
  $('tr-apply-here').disabled = !selectedId || !ready;
}

function trUpdateChips(mapped, missing) {
  if ($('tr-cnt-req')) $('tr-cnt-req').textContent = missing ? String(missing) : '0';
  if ($('tr-cnt-mapped')) $('tr-cnt-mapped').textContent = String(mapped);
  const issEntries = Object.entries(tr.issueCols).filter(([col]) => tr.tgtCols.some((c) => c.name === col));
  const issCnt = issEntries.length;
  const hasErr = issEntries.some(([, lvl]) => lvl === 'error');
  const chIss = $('tr-chip-issues');
  if (chIss) {
    chIss.hidden = !issCnt;
    chIss.classList.toggle('has-err', hasErr);
    $('tr-cnt-issues').textContent = String(issCnt);
    if (!issCnt && tr.mapFilter === 'issues') {
      tr.mapFilter = 'all';
      $$('#tr-map-chips .tr-chip').forEach((b) => b.classList.toggle('active', b.dataset.mfilter === 'all'));
    }
  }
}

function trRenderSticky(summary = null) {
  const bar = $('tr-sticky-bar');
  if (!bar) return;
  bar.hidden = $('tr-mapping-card').hidden;
  $('tr-st-save').disabled = $('tr-save').disabled;
  $('tr-st-run').disabled = $('tr-run').disabled;
  const st = $('tr-sticky-status');
  if (!st) return;
  if (summary) {
    st.innerHTML = summary;
    return;
  }
  const missing = tr.tgtCols.filter((t) => isRequired(t) && !tr.map[t.name]?.mode).length;
  const mapped = tr.tgtCols.filter((t) => tr.map[t.name]?.mode).length;
  if (lastPreflight) {
    st.innerHTML = `<span class="badge ok">${esc(L(`✓ Siap transfer (${fmt(lastPreflight.rows)} baris)`, `✓ Ready to transfer (${fmt(lastPreflight.rows)} rows)`))}</span>`;
  } else if (missing) {
    st.innerHTML = `<span class="danger-text"><b>${missing}</b> ${esc(L('kolom wajib belum diisi', 'required column(s) unmapped'))}</span> · ${mapped}/${tr.tgtCols.length} ${esc(L('dipetakan', 'mapped'))}`;
  } else {
    st.innerHTML = `<span class="muted">${mapped}/${tr.tgtCols.length} ${esc(L('kolom dipetakan · klik Validasi Penuh untuk menjalankan', 'columns mapped · click Full Validation to proceed'))}</span>`;
  }
}

async function trLoadSavedList() {
  tr.saved = await api('transfer_saved_list');
  const sel = $('tr-saved');
  const keep = tr.savedId && tr.saved.some((x) => x.id === tr.savedId) ? tr.savedId : '';
  if (!keep) { tr.savedId = null; tr.savedBase = ''; }
  sel.innerHTML = `<option value="">${esc(L(`— Pilih pemetaan tersimpan (${tr.saved.length}) —`, `— Select saved mapping (${tr.saved.length}) —`))}</option>` +
    tr.saved.map((x) => {
      const pair = [x.src_table, x.tgt_table].filter(Boolean).join(' → ');
      const cnt = (x.mappings || []).length;
      return `<option value="${esc(x.id)}">${esc(x.name)}${pair ? ` (${esc(pair)} · ${cnt} ${L('kol', 'cols')})` : ''}</option>`;
    }).join('');
  sel.value = keep;
  syncCombo(sel);
  trRenderSavedBar();
}

async function trSelectSide(side, connId, dbName, tableName) {
  const cEl = $(`tr-${side}`), dEl = $(`tr-${side}-db`), tEl = $(`tr-${side}-table`);
  if (connId && [...cEl.options].some((o) => o.value === connId)) {
    cEl.value = connId;
    ls.set('sel.' + cEl.id, connId);
    syncCombo(cEl);
  }
  trSyncSideLabels();
  await fillDbSelect(cEl, dEl);
  if (dbName && [...dEl.options].some((o) => o.value === dbName)) {
    dEl.value = dbName;
    ls.set('sel.' + dEl.id, dbName);
    syncCombo(dEl);
  }
  await fillTableSelect(cEl, dEl, tEl, { includeViews: side === 'src' });
  if (tableName && [...tEl.options].some((o) => o.value === tableName)) {
    tEl.value = tableName;
    ls.set('sel.' + tEl.id, tableName);
    syncCombo(tEl);
  }
}

async function trApplySaved(x, { keepId = true } = {}) {
  tr.joins = JSON.parse(JSON.stringify(x.joins || []));
  tr.joinCols = {};
  await trEnsureAllJoinCols(tr.joins);
  const srcNames = new Set(tr.srcCols.map((c) => c.name));
  const tgtNames = new Set(tr.tgtCols.map((c) => c.name));
  tr.map = {};
  let applied = 0, skippedTgt = 0, skippedSrc = 0;
  for (const raw of (x.mappings || [])) {
    if (!tgtNames.has(raw.target)) { skippedTgt++; continue; }
    const m = JSON.parse(JSON.stringify(raw));
    delete m.target;
    const origSrc = m.sources || [];
    m.sources = origSrc.filter((s) => srcNames.has(s));
    if (origSrc.length && !m.sources.length && ['column', 'concat', 'lookup', 'valuemap', 'firstfilled'].includes(m.mode)) {
      skippedSrc++;
      continue;
    }
    if (m.mode === 'firstfilled') {
      m.ff_labels = (m.value_map || []).length > 0;
      ffSync(m);
    }
    tr.map[raw.target] = m;
    applied++;
  }
  if (x.where_clause != null) $('tr-where').value = x.where_clause;
  if (x.write_mode && [...$('tr-mode').options].some((o) => o.value === x.write_mode)) {
    $('tr-mode').value = x.write_mode;
    syncCombo($('tr-mode'));
  }
  if (x.batch_size) $('tr-batch').value = x.batch_size;
  if (x.limit != null) $('tr-limit').value = x.limit || '';
  if (x.atomic != null) $('tr-atomic').checked = !!x.atomic;
  if (x.truncate_first != null) $('tr-truncate').checked = !!x.truncate_first;
  if (keepId) {
    tr.savedId = x.id;
    tr.savedBase = trSnap(x);
    $('tr-saved').value = x.id;
    syncCombo($('tr-saved'));
  }
  renderJoins();
  renderMapping();
  invalidatePreflight();
  const notes = [];
  if (skippedTgt) notes.push(L(`${skippedTgt} kolom tujuan tidak ada di tabel ini`, `${skippedTgt} target column(s) missing in this table`));
  if (skippedSrc) notes.push(L(`${skippedSrc} kolom sumber tidak ditemukan`, `${skippedSrc} source column(s) not found`));
  toast(L(
    `Pemetaan "${x.name}" dimuat (${applied} kolom dipetakan${notes.length ? ' · ' + notes.join(', ') : ''}).`,
    `Mapping "${x.name}" loaded (${applied} column(s) mapped${notes.length ? ' · ' + notes.join(', ') : ''}).`
  ), notes.length ? 'info' : 'ok');
}

async function trOpenSaved(id) {
  const x = tr.saved.find((item) => item.id === id);
  if (!x) {
    tr.savedId = null;
    tr.savedBase = '';
    trRenderSavedBar();
    return;
  }
  tr.loadingSaved = true;
  try {
    tr.issueCols = {};
    tr.mapFilter = 'all';
    $$('#tr-map-chips .tr-chip').forEach((b) => b.classList.toggle('active', b.dataset.mfilter === 'all'));
    await trSelectSide('src', x.src_conn, x.src_db, x.src_table);
    await trSelectSide('tgt', x.tgt_conn, x.tgt_db, x.tgt_table);
    const ready = Boolean($('tr-src-table').value && $('tr-tgt-table').value);
    $('tr-mapping-card').hidden = $('tr-options-card').hidden = !ready;
    $('tr-sticky-bar').hidden = !ready;
    $('tr-result').innerHTML = '';
    if (!ready) {
      tr.savedId = x.id;
      tr.savedBase = trSnap(x);
      trRenderSavedBar();
      toast(L(
        `Tabel "${x.src_table} → ${x.tgt_table}" belum ditemukan pada koneksi aktif. Pilih tabel lalu klik "Terapkan ke Tabel Ini".`,
        `Tables "${x.src_table} → ${x.tgt_table}" were not found on active connections. Select tables then click "Apply to selected tables".`
      ), 'err');
      return;
    }
    await trFetchCols();
    await trApplySaved(x, { keepId: true });
  } finally {
    tr.loadingSaved = false;
  }
}

async function trSave(asNew = false) {
  if (!$('tr-src-table').value || !$('tr-tgt-table').value) throw L('Pilih tabel sumber dan tabel tujuan terlebih dahulu.', 'Select source and target tables first.');
  const spec = buildSpec();
  if (!spec.mappings.length) throw L('Belum ada kolom yang dipetakan untuk disimpan.', 'No mapped columns to save.');
  const existing = !asNew && tr.savedId ? tr.saved.find((x) => x.id === tr.savedId) : null;
  const defName = existing
    ? existing.name
    : (asNew && tr.savedId ? (tr.saved.find((x) => x.id === tr.savedId)?.name || `${spec.src_table} → ${spec.tgt_table}`) + L(' (salinan)', ' (copy)') : `${spec.src_table} → ${spec.tgt_table}`);
  const ok = await dialog({
    title: existing ? L('Simpan Pemetaan Kolom', 'Save Column Mapping') : L('Simpan Pemetaan Kolom Baru', 'Save New Column Mapping'),
    body: `<label>${esc(L('Nama pemetaan', 'Mapping name'))}<input id="trs-name" value="${esc(defName)}" placeholder="${esc(L('mis. peg_keluar → pegawai_keluar', 'e.g. old_staff → employees'))}"></label>
      <p class="hint">${esc(L(
        `Menyimpan konfigurasi ${fmt(spec.mappings.length)} kolom (${spec.src_db}.${spec.src_table} → ${spec.tgt_db}.${spec.tgt_table}) beserta opsi transfer di Mac ini.`,
        `Saves configuration for ${fmt(spec.mappings.length)} column(s) (${spec.src_db}.${spec.src_table} → ${spec.tgt_db}.${spec.tgt_table}) and transfer options on this Mac.`
      ))}</p>`,
    yes: tt('common.save', null, 'Simpan'),
  });
  if (!ok) return;
  const name = $('trs-name').value.trim();
  if (!name) throw L('Nama pemetaan wajib diisi.', 'Mapping name is required.');
  const payload = trSavedPayload(existing ? existing.id : '', name);
  const saved = await api('transfer_saved_save', { mapping: payload });
  tr.savedId = saved.id;
  tr.savedBase = trSnap(saved);
  await trLoadSavedList();
  toast(L(`Pemetaan "${saved.name}" disimpan (${saved.mappings.length} kolom).`, `Mapping "${saved.name}" saved (${saved.mappings.length} column(s)).`), 'ok');
}

async function trDeleteSaved() {
  const id = $('tr-saved').value || tr.savedId;
  const x = tr.saved.find((item) => item.id === id);
  if (!x) return;
  const ok = await dialog({
    title: L('Hapus pemetaan tersimpan?', 'Delete saved mapping?'),
    body: `<p>${L(`Pemetaan <b>${esc(x.name)}</b> (${esc(x.src_table)} → ${esc(x.tgt_table)}) dihapus dari daftar. Database tidak terpengaruh.`, `Mapping <b>${esc(x.name)}</b> (${esc(x.src_table)} → ${esc(x.tgt_table)}) will be removed. Databases are unaffected.`)}</p>`,
    yes: tt('common.delete', null, 'Hapus'),
    danger: true,
  });
  if (!ok) return;
  await api('transfer_saved_delete', { id: x.id });
  if (tr.savedId === x.id) { tr.savedId = null; tr.savedBase = ''; }
  await trLoadSavedList();
  toast(L(`Pemetaan "${x.name}" dihapus.`, `Mapping "${x.name}" deleted.`), 'info');
}

/* ------------------------------------------------------------- Bantuan perbaikan error (Validasi Penuh) */
/** Sorot baris kolom tujuan di editor pemetaan. */
function trGoto(target) {
  tr.mapFilter = 'all';
  $$('#tr-map-chips .tr-chip').forEach((b) => b.classList.toggle('active', b.dataset.mfilter === 'all'));
  $('tr-map-filter').value = '';
  trApplyMapFilter();
  const row = document.querySelector(`#tr-mapping tr[data-name="${CSS.escape(target)}"]`);
  if (!row) return toast(L(`Kolom ${target} tidak ditemukan di pemetaan.`, `Column ${target} not found in mapping.`), 'err');
  row.scrollIntoView({ behavior: 'smooth', block: 'center' });
  row.classList.remove('flash');
  void row.offsetWidth;
  row.classList.add('flash');
}

/** Ekspresi SQL dasar dari konfigurasi pemetaan kolom saat ini (untuk prefill dialog perbaikan). */
function baseExprOf(m) {
  if (m.mode === 'expr' && (m.expr || '').trim()) return m.expr.trim();
  if (m.mode === 'column' && m.sources?.[0]) return sqlCol(m.sources[0]);
  if (m.mode === 'concat' && m.sources?.length) return `CONCAT_WS(${sqlLit(m.separator ?? '')}, ${m.sources.map(sqlCol).join(', ')})`;
  if (m.mode === 'constant') return sqlLit(m.constant ?? '');
  return m.sources?.[0] ? sqlCol(m.sources[0]) : 'NULL';
}

/** Terapkan aksi perbaikan dari panel temuan, lalu jalankan Validasi Penuh lagi. */
async function trApplyFix(issue, id) {
  if (id === 'export_skipped') return trExportSkipped(buildSpec());
  const name = issue.target;
  const m = tr.map[name];
  if (!m) throw L(`Kolom ${name} belum dipetakan.`, `Column ${name} is not mapped.`);
  switch (id) {
    case 'skip_rows': {
      const ok = await dialog({
        title: L('Lewati baris yang bermasalah?', 'Skip failing rows?'),
        body: `<p>${L(`Baris sumber yang akan gagal di kolom <b class="mono">${esc(name)}</b>${issue.rows ? ` (${fmt(issue.rows)} baris untuk temuan ini)` : ''} <b>tidak dimigrasikan</b>. Baris lain tetap ditransfer dan diverifikasi seperti biasa.`, `Source rows that fail on <b class="mono">${esc(name)}</b>${issue.rows ? ` (${fmt(issue.rows)} rows for this issue)` : ''} <b>will not be migrated</b>. All other rows continue normally.`)}</p>
          <p class="hint">${esc(issue.message)}</p>
          <ul><li>${esc(L('Semua masalah di kolom ini ikut dilewati: nilai tak ketemu/tak terdaftar, terlalu panjang, NULL di kolom NOT NULL, tanggal 0000, bukan angka.', 'All issues on this column will be skipped: lookup misses, unmapped values, overflow, NULLs on NOT NULL, 0000 dates, non-numeric text.'))}</li>
          <li>${esc(L('Database asal tidak berubah. Jumlah dan contoh baris tampil di Validasi Penuh; daftarnya bisa disimpan sebagai CSV.', 'Source database is untouched. Counts and examples appear in Full Validation and can be exported as CSV.'))}</li>
          <li>${esc(L('Saat menjalankan transfer Anda diminta mengonfirmasi jumlah baris yang dilewati.', 'You will confirm the skipped row count before running transfer.'))}</li></ul>`,
        yes: L('Lewati baris', 'Skip rows'),
        danger: true,
      });
      if (!ok) return;
      m.skip_bad = true;
      break;
    }
    case 'skip_off': m.skip_bad = false; break;
    case 'exact_match': m.match_mode = 'exact'; break;
    case 'on_missing_null': m.on_missing = 'null'; break;
    case 'on_missing_keep': m.on_missing = 'keep'; break;
    case 'overflow_null': m.on_overflow = 'null'; m.transforms = (m.transforms || []).filter((x) => x !== 'truncate_len'); break;
    case 'overflow_trunc': m.on_overflow = 'truncate'; break;
    case 'digits_only':
    case 'bool_to_01':
    case 'zero_date_null':
    case 'mmyyyy_to_yyyymm':
    case 'yyyymm_to_mmyyyy': m.transforms = [...new Set([...(m.transforms || []), id])]; break;
    case 'ff_first': ffShare(m, (o) => { o.on_conflict = 'first'; }); break;
    case 'fill_default': {
      const tc = tr.tgtCols.find((c) => c.name === name);
      const isDate = tc?.class === 'date';
      const def = m.if_null ?? (tc?.default && !String(tc.default).startsWith('0000-00-00') ? tc.default : isDate ? '1970-01-01' : tc?.class === 'num' ? '0' : '');
      const others = tr.tgtCols
        .filter((c) => c.name !== name && c.class === tc?.class && !c.nullable && tr.map[c.name]?.mode && tr.map[c.name].mode !== 'lookup' && tr.map[c.name].if_null == null)
        .map((c) => c.name);
      const ok = await dialog({
        title: L(`Isi nilai pengganti untuk ${name}`, `Set fallback value for ${name}`),
        body: `<p>${L(`Baris yang hasil pemetaannya <b>NULL</b>${isDate ? ', kosong, atau <code>0000-00-00</code>' : ''} pada kolom <b class="mono">${esc(name)}</b> (${esc(tc?.col_type || '')}) akan diisi dengan nilai berikut agar seluruh baris tetap dapat ditransfer:`, `Rows whose mapped value is <b>NULL</b>${isDate ? ', empty, or <code>0000-00-00</code>' : ''} on <b class="mono">${esc(name)}</b> (${esc(tc?.col_type || '')}) will receive this fallback value:`)}</p>
          <label>${esc(L('Nilai pengganti', 'Fallback value'))}<input id="trf-val" class="mono" value="${esc(def)}" placeholder="${isDate ? '1970-01-01' : ''}"></label>
          ${isDate ? `<p class="hint">${L('MariaDB versi baru (strict mode) menolak tanggal <code>0000-00-00</code>. Gunakan tanggal valid seperti <code>1970-01-01</code> atau <code>1900-01-01</code>.', 'Modern MariaDB/MySQL (strict mode) rejects <code>0000-00-00</code> dates. Use a valid date such as <code>1970-01-01</code> or <code>1900-01-01</code>.')}</p>` : ''}
          ${others.length ? `<label class="check"><input type="checkbox" id="trf-all" checked> ${L(`Terapkan juga ke kolom ${esc(tc?.class === 'date' ? 'tanggal' : 'NOT NULL')} lain (${others.map((x) => `<span class="mono">${esc(x)}</span>`).join(', ')})`, `Also apply to other ${esc(tc?.class === 'date' ? 'date' : 'NOT NULL')} columns (${others.map((x) => `<span class="mono">${esc(x)}</span>`).join(', ')})`)}</label>` : ''}`,
        yes: L('Terapkan', 'Apply'),
      });
      if (!ok) return;
      const val = $('trf-val').value;
      if (isDate && val.trim().startsWith('0000-00-00')) throw L("Tanggal '0000-00-00' ditolak MariaDB versi baru (strict mode). Gunakan tanggal valid seperti '1970-01-01' atau '1900-01-01'.", "Date '0000-00-00' is rejected in strict mode. Use a valid date such as '1970-01-01' or '1900-01-01'.");
      m.if_null = val;
      if (others.length && $('trf-all')?.checked) {
        for (const o of others) tr.map[o].if_null = val;
      }
      break;
    }
    case 'fallback_col': {
      const tc = tr.tgtCols.find((c) => c.name === name);
      const isDate = tc?.class === 'date';
      const curExpr = baseExprOf(m);
      const src0 = m.sources?.[0] || '';
      const sorted = [...tr.srcCols].sort((a, b) => Number(b.class === tc?.class) - Number(a.class === tc?.class));
      const suggested = sorted.find((c) => c.name !== src0 && c.class === tc?.class)?.name || '';
      const opts = `<option value="">${esc(L('— tidak ada (pakai nilai default saja) —', '— none (use default value only) —'))}</option>` +
        sorted.map((c) => `<option value="${esc(c.name)}" ${c.name === suggested ? 'selected' : ''}>${esc(c.name)}  (${esc(c.col_type)})</option>`).join('');
      const compose = (fbCol, defVal, cleanEmpty) => {
        const clean = (e) => {
          if (!cleanEmpty) return e;
          if (trSrcMysql()) {
            return isDate
              ? `IF((${e}) IS NULL OR TRIM(CAST((${e}) AS CHAR)) = '' OR CAST((${e}) AS CHAR) LIKE '0000-00-00%', NULL, (${e}))`
              : `IF((${e}) IS NULL OR TRIM(CAST((${e}) AS CHAR)) = '', NULL, (${e}))`;
          }
          return isDate
            ? `CASE WHEN (${e}) IS NULL OR TRIM(CAST((${e}) AS TEXT)) = '' OR CAST((${e}) AS TEXT) LIKE '0000-00-00%' THEN NULL ELSE (${e}) END`
            : `CASE WHEN (${e}) IS NULL OR TRIM(CAST((${e}) AS TEXT)) = '' THEN NULL ELSE (${e}) END`;
        };
        const parts = m.mode === 'null' ? [] : [clean(curExpr)];
        if (fbCol) parts.push(clean(sqlCol(fbCol)));
        if (defVal !== '') parts.push(sqlLit(defVal));
        return parts.length === 1 ? parts[0] : `COALESCE(${parts.join(', ')})`;
      };
      const ok = await dialog({
        title: L(`Fallback ke kolom lain untuk ${name}`, `Fallback to another column for ${name}`),
        wide: true,
        body: `<p>${L(`Jika sumber utama (<span class="mono">${esc(curExpr)}</span>) bernilai kosong/NULL${isDate ? '/<code>0000-00-00</code>' : ''}, ambil nilainya dari kolom sumber lain atau nilai default:`, `If primary source (<span class="mono">${esc(curExpr)}</span>) is empty/NULL${isDate ? '/<code>0000-00-00</code>' : ''}, fall back to another column or default value:`)}</p>
          <label>${esc(L('Kolom sumber pengganti (fallback)', 'Fallback source column'))}<select id="trfb-col">${opts}</select></label>
          <label class="check"><input type="checkbox" id="trfb-clean" checked> ${isDate ? L('Anggap tanggal <code>0000-00-00</code> dan teks kosong sebagai NULL', 'Treat <code>0000-00-00</code> dates and blanks as NULL') : esc(L('Anggap teks kosong/spasi sebagai NULL', 'Treat empty/blank text as NULL'))}</label>
          <label>${esc(L('Nilai default terakhir (opsional)', 'Final default value (optional)'))}<input id="trfb-def" class="mono" value="${esc(m.if_null ?? '')}" placeholder="${esc(isDate ? L('mis. 1970-01-01', 'e.g. 1970-01-01') : tc?.class === 'num' ? L('mis. 0', 'e.g. 0') : L('kosongkan bila tidak perlu', 'leave blank if unused'))}"></label>
          <p class="hint">${esc(L('Pratinjau ekspresi SQL:', 'SQL expression preview:'))}</p><pre id="trfb-preview" class="mono small"></pre>`,
        yes: L('Terapkan', 'Apply'),
        onOpen: () => {
          const update = () => {
            $('trfb-preview').textContent = compose($('trfb-col').value, $('trfb-def').value, $('trfb-clean').checked);
          };
          $('trfb-col').onchange = update;
          $('trfb-clean').onchange = update;
          $('trfb-def').oninput = update;
          update();
        },
      });
      if (!ok) return;
      const fbCol = $('trfb-col').value;
      const defVal = $('trfb-def').value;
      if (!fbCol && defVal === '') throw L('Pilih kolom fallback atau isi nilai default terakhir.', 'Pick a fallback column or provide a default value.');
      if (isDate && defVal.trim().startsWith('0000-00-00')) throw L("Tanggal '0000-00-00' ditolak MariaDB versi baru (strict mode). Gunakan tanggal valid seperti '1970-01-01' atau '1900-01-01'.", "Date '0000-00-00' is rejected in strict mode. Use a valid date such as '1970-01-01' or '1900-01-01'.");
      m.mode = 'expr';
      m.expr = compose(fbCol, defVal, $('trfb-clean').checked);
      m.sources = [];
      m.transforms = (m.transforms || []).filter((x) => x !== 'zero_date_null' && x !== 'null_if_empty');
      if (defVal !== '') delete m.if_null;
      break;
    }
    case 'custom_expr': {
      const tc = tr.tgtCols.find((c) => c.name === name);
      const src0 = m.sources?.[0] || '';
      const base = baseExprOf(m);
      let tpl = base;
      if (m.mode === 'expr' && (m.expr || '').trim()) {
        tpl = m.expr.trim();
      } else if (issue.category === 'angka' && /tinyint\(1\)|bit\(1\)|bool/i.test(tc?.col_type || '')) {
        tpl = `CASE WHEN LOWER(TRIM(CAST(${base} AS CHAR))) IN ('1', 'y', 'ya', 'yes', 'true', 't') THEN 1 ELSE 0 END`;
      } else if ((issue.category === 'null' || issue.category === 'tanggal') && tc?.class === 'date') {
        const alt = tr.srcCols.find((c) => c.name !== src0 && c.class === 'date')?.name;
        tpl = alt ? `COALESCE(NULLIF(${base}, '0000-00-00'), ${sqlCol(alt)})` : `COALESCE(NULLIF(${base}, '0000-00-00'), '1970-01-01')`;
      } else if (issue.category === 'null') {
        const alt = tr.srcCols.find((c) => c.name !== src0 && c.class === tc?.class)?.name;
        tpl = `COALESCE(${base}, ${alt ? sqlCol(alt) : sqlLit(tc?.class === 'num' ? '0' : '')})`;
      }
      const ok = await dialog({
        title: L(`Ekspresi SQL kustom untuk ${name}`, `Custom SQL expression for ${name}`),
        wide: true,
        body: `<p>${L(`Tulis ekspresi SQL untuk kolom <b class="mono">${esc(name)}</b> (${esc(tc?.col_type || '')}). Boleh merujuk kolom sumber lain dan fungsi MariaDB.`, `Write a SQL expression for <b class="mono">${esc(name)}</b> (${esc(tc?.col_type || '')}). You may reference other source columns and SQL functions.`)}</p>
          <textarea id="trex-sql" class="mono expr-input" rows="4">${esc(tpl)}</textarea>
          <div class="inline" style="margin-top:6px">
            <select id="trex-ins" style="max-width:240px">${srcOptions('', L('+ sisipkan kolom sumber', '+ insert source column'))}</select>
            <span class="hint">${L('Contoh:', 'Examples:')} <code>COALESCE(NULLIF(tg2, '0000-00-00'), tgl)</code> · <code>CASE WHEN ckd = 'Y' THEN 1 ELSE 0 END</code></span>
          </div>`,
        yes: L('Terapkan', 'Apply'),
        onOpen: () => {
          $('trex-ins').onchange = () => {
            const sel = $('trex-ins');
            if (!sel.value) return;
            const ta = $('trex-sql');
            const ins = sqlCol(sel.value);
            const cur = ta.value;
            const a = ta.selectionStart ?? cur.length;
            const b = ta.selectionEnd ?? cur.length;
            ta.value = cur.slice(0, a) + ins + cur.slice(b);
            sel.value = '';
            ta.focus();
            ta.setSelectionRange(a + ins.length, a + ins.length);
          };
          setTimeout(() => $('trex-sql')?.focus(), 40);
        },
      });
      if (!ok) return;
      const val = $('trex-sql').value.trim();
      if (!val) throw L('Ekspresi SQL belum diisi.', 'SQL expression is empty.');
      m.mode = 'expr';
      m.expr = val;
      m.sources = [];
      m.transforms = [];
      delete m.if_null;
      break;
    }
    case 'add_to_map':
      await vmFetch(m, name);
      trGoto(name);
      toast(L('Nilai baru ditambahkan ke daftar. Isi nilai tujuannya, lalu jalankan Validasi Penuh lagi.', 'Added values to list. Fill in targets, then re-run Full Validation.'), 'info');
      return;
    default: throw L(`Aksi ${id} tidak dikenal.`, `Unknown action: ${id}.`);
  }
  renderMapping();
  toast(L(`Perbaikan diterapkan pada ${name}. Validasi Penuh dijalankan ulang…`, `Applied fix on ${name}. Re-running Full Validation…`), 'ok');
  await preflight(true, $('tr-preview'));
}

/** Simpan daftar baris yang dilewati (opsi "lewati baris") ke CSV. */
async function trExportSkipped(spec) {
  const dir = await api('default_export_dir').catch(() => '');
  const stamp = new Date().toISOString().slice(0, 16).replace(/[-:]/g, '').replace('T', '_');
  const def = joinPath(dir, `baris-dilewati_${spec.tgt_table}_${stamp}.csv`);
  const ok = await dialog({
    title: L('Simpan daftar baris yang dilewati', 'Save skipped rows list'),
    body: `<p class="hint">${esc(L('File CSV berisi kunci primer, kolom tujuan, alasan, dan nilai asal setiap baris yang tidak dimigrasikan (maks 100.000 baris). Berkas berisi data: simpan di tempat yang aman.', 'CSV file containing primary key, target column, reason, and source values for skipped rows (max 100,000 rows). Store safely as it contains row data.'))}</p>${trPathField('trk-path', def)}`,
    yes: tt('common.save', null, 'Simpan'),
    onOpen: () => {
      $('trk-path-browse').onclick = safe(async () => {
        const p = await nativeFileDialog('save', { title: L('Simpan daftar baris yang dilewati', 'Save skipped rows list'), defaultPath: $('trk-path').value, filters: [{ name: 'CSV', extensions: ['csv'] }] });
        if (p) $('trk-path').value = p;
      });
    },
  });
  if (!ok) return;
  const path = $('trk-path').value.trim();
  if (!path) throw L('Pilih lokasi file CSV.', 'Select CSV file path.');
  let r;
  try {
    r = await api('transfer_export_skipped', { spec, path });
  } catch (e) {
    if (!/sudah ada|already exists/i.test(String(e))) throw e;
    if (!(await dialog({ title: L('Timpa file?', 'Overwrite file?'), body: `<p>${esc(String(e))} ${esc(L('Timpa file tersebut?', 'Overwrite that file?'))}</p>`, yes: L('Timpa', 'Overwrite'), danger: true }))) return;
    r = await api('transfer_export_skipped', { spec, path, overwrite: true });
  }
  toast(L(`${fmt(r.rows)} baris disimpan ke ${r.path}${r.truncated ? ' (dipotong: lebih dari 100.000 baris)' : ''}.`, `${fmt(r.rows)} rows saved to ${r.path}${r.truncated ? ' (truncated at 100,000 rows)' : ''}.`), 'ok');
}

/** Field path + tombol "Pilih…" (dialog file macOS) di dalam dialog ekspor/impor pemetaan. */
function trPathField(id, value) {
  return `<label>${esc(L('File', 'File'))}<div class="q-row" style="margin:0"><input id="${id}" class="mono" style="flex:1" value="${esc(value)}" placeholder="/Users/…/pemetaan.json"><button type="button" class="btn ghost" id="${id}-browse">${esc(tt('common.browse', null, 'Pilih…'))}</button></div></label>`;
}

async function trExportSaved(preselectId) {
  if (!tr.saved.length) throw L('Belum ada pemetaan tersimpan untuk diekspor.', 'No saved mappings to export.');
  const sel = preselectId ?? ($('tr-saved').value || tr.savedId);
  const dir = await api('default_export_dir').catch(() => '');
  const stamp = new Date().toISOString().slice(0, 10).replace(/-/g, '');
  const def = joinPath(dir, `pemetaan-transfer_${stamp}.json`);
  const items = tr.saved.map((x) => `<label class="check" title="${esc(x.name)}"><input type="checkbox" class="trx-item" value="${esc(x.id)}" ${!sel || x.id === sel ? 'checked' : ''}> ${esc(x.name)} <span class="hint">${esc([x.src_table, x.tgt_table].filter(Boolean).join(' → '))}</span></label>`).join('');
  const ok = await dialog({
    title: L('Ekspor Pemetaan Tersimpan', 'Export Saved Mappings'),
    body: `<p class="hint">${L('Pilih pemetaan yang diekspor ke file JSON. File bisa diimpor kembali di Mac lain melalui tombol <b>Impor…</b>.', 'Select mappings to export as JSON. You can import them on another Mac via <b>Import…</b>.')}</p>
      <div style="max-height:240px;overflow:auto;margin:8px 0"><label class="check"><input type="checkbox" id="trx-all"> <b>${esc(L('Pilih semua', 'Select all'))}</b></label>${items}</div>
      ${trPathField('trx-path', def)}`,
    yes: L('Ekspor', 'Export'),
    onOpen: () => {
      const all = $('trx-all'), boxes = $$('#dialog-body .trx-item');
      const sync = () => { all.checked = boxes.every((b) => b.checked); };
      sync();
      all.onchange = () => boxes.forEach((b) => { b.checked = all.checked; });
      boxes.forEach((b) => { b.onchange = sync; });
      $('trx-path-browse').onclick = safe(async () => {
        const p = await nativeFileDialog('save', { title: L('Simpan file pemetaan', 'Save mapping file'), defaultPath: $('trx-path').value, filters: [{ name: L('Pemetaan (JSON)', 'Mappings (JSON)'), extensions: ['json'] }] });
        if (p) $('trx-path').value = p;
      });
    },
  });
  if (!ok) return;
  const ids = $$('#dialog-body .trx-item').filter((b) => b.checked).map((b) => b.value);
  const path = $('trx-path').value.trim();
  if (!ids.length) throw L('Pilih minimal satu pemetaan untuk diekspor.', 'Select at least one mapping to export.');
  if (!path) throw L('Path file ekspor wajib diisi.', 'Export file path is required.');
  const r = await api('transfer_saved_export', { ids, path });
  toast(L(`${fmt(r.count)} pemetaan diekspor ke ${r.path}.`, `Exported ${fmt(r.count)} mapping(s) to ${r.path}.`), 'ok');
}

async function trImportSaved() {
  const ok = await dialog({
    title: L('Impor Pemetaan', 'Import Mappings'),
    body: `<p class="hint">${L('Pilih file <code>.json</code> hasil <b>Ekspor…</b>. Pemetaan ditambahkan ke daftar; yang namanya sudah ada diberi akhiran <i>(impor)</i>, tidak ada yang ditimpa.', 'Pick an exported <code>.json</code> file. Existing names receive an <i>(impor)</i> suffix so nothing is overwritten.')}</p>
      ${trPathField('tri-path', '')}`,
    yes: L('Impor', 'Import'),
    onOpen: () => {
      $('tri-path-browse').onclick = safe(async () => {
        const p = await nativeFileDialog('open', { title: L('Pilih file pemetaan', 'Select mapping file'), multiple: false, directory: false, filters: [{ name: L('Pemetaan (JSON)', 'Mappings (JSON)'), extensions: ['json'] }] });
        if (p) $('tri-path').value = p;
      });
    },
  });
  if (!ok) return;
  const path = $('tri-path').value.trim();
  if (!path) throw L('Pilih file pemetaan yang akan diimpor.', 'Select a mapping file to import.');
  const r = await api('transfer_saved_import', { path });
  await trLoadSavedList();
  const notes = [];
  if (r.renamed) notes.push(L(`${r.renamed} diganti nama karena sudah ada`, `${r.renamed} renamed due to duplicate names`));
  if (r.skipped) notes.push(L(`${r.skipped} dilewati (tidak valid)`, `${r.skipped} skipped (invalid)`));
  toast(L(
    `${fmt(r.added.length)} pemetaan diimpor: ${r.added.join(', ')}${notes.length ? ' · ' + notes.join(', ') : ''}. Pilih dari daftar untuk memuatnya.`,
    `Imported ${fmt(r.added.length)} mapping(s): ${r.added.join(', ')}${notes.length ? ' · ' + notes.join(', ') : ''}.`
  ), notes.length ? 'info' : 'ok');
}

$('tr-saved').addEventListener('change', safe(async (e) => {
  const id = e.target.value;
  if (!id) { tr.savedId = null; tr.savedBase = ''; trRenderSavedBar(); return; }
  await trOpenSaved(id);
}));
$('tr-apply-here').onclick = safe(async () => {
  const id = $('tr-saved').value || tr.savedId;
  const x = tr.saved.find((item) => item.id === id);
  if (!x) throw L('Pilih pemetaan tersimpan terlebih dahulu.', 'Select a saved mapping first.');
  if (!$('tr-src-table').value || !$('tr-tgt-table').value) throw L('Pilih tabel sumber dan tujuan terlebih dahulu.', 'Select source and target tables first.');
  await trApplySaved(x, { keepId: false });
});

$('tr-add-join').onclick = () => {
  tr.joins.push({ kind: 'LEFT', table: '', alias: trNextJoinAlias(), on: [{ left: '', right: '' }], loose: false });
  renderJoins();
  invalidatePreflight();
  saveMap();
};
$('tr-joins-list').addEventListener('change', safe(async (e) => {
  const el = e.target, ji = el.dataset.ji, jk = el.dataset.jk;
  if (ji == null) return;
  const idx = Number(ji), j = tr.joins[idx];
  if (!j) return;
  if (jk === 'kind') j.kind = el.value;
  else if (jk === 'loose') j.loose = el.checked;
  else if (jk === 'alias') {
    const oldAlias = j.alias;
    const nextAlias = el.value.trim();
    if (!nextAlias) { el.value = oldAlias; return; }
    j.alias = nextAlias;
    if (oldAlias && oldAlias !== nextAlias) {
      const oldPfx = oldAlias + '.', newPfx = nextAlias + '.';
      for (const m of Object.values(tr.map)) {
        if (m.sources) m.sources = m.sources.map((s) => s.startsWith(oldPfx) ? newPfx + s.slice(oldPfx.length) : s);
      }
      for (let k = idx + 1; k < tr.joins.length; k++) {
        for (const p of (tr.joins[k].on || [])) {
          if (p.left?.startsWith(oldPfx)) p.left = newPfx + p.left.slice(oldPfx.length);
        }
      }
    }
    trRebuildSrcCols();
    renderMapping();
  } else if (jk === 'table') {
    const oldTable = j.table;
    j.table = el.value;
    j.on = [{ left: '', right: '' }];
    if (j.table) {
      await trFetchJoinCols(j.table);
      trSuggestJoinOn(j, idx);
    } else if (oldTable) {
      trRebuildSrcCols();
    }
    renderJoins();
    renderMapping();
    return;
  } else if (jk === 'on-left') {
    j.on[Number(el.dataset.oi)].left = el.value;
  } else if (jk === 'on-right') {
    j.on[Number(el.dataset.oi)].right = el.value;
  }
  saveMap();
  invalidatePreflight();
}));
$('tr-joins-list').addEventListener('click', (e) => {
  const el = e.target.closest('[data-jk]');
  if (!el || el.dataset.ji == null) return;
  const idx = Number(el.dataset.ji), j = tr.joins[idx];
  if (!j) return;
  if (el.dataset.jk === 'add-on') {
    j.on.push({ left: '', right: '' });
  } else if (el.dataset.jk === 'rm-on') {
    j.on.splice(Number(el.dataset.oi), 1);
  } else if (el.dataset.jk === 'rm-join') {
    const rmAlias = j.alias;
    tr.joins.splice(idx, 1);
    trRebuildSrcCols();
    if (rmAlias) {
      const pfx = rmAlias + '.';
      for (const m of Object.values(tr.map)) {
        if (m.sources) m.sources = m.sources.filter((s) => !s.startsWith(pfx));
      }
    }
    renderMapping();
  } else return;
  renderJoins();
  saveMap();
  invalidatePreflight();
});
$('tr-save').onclick = safe(() => trSave(false));
$('tr-save-as').onclick = safe(() => trSave(true));
$('tr-saved-del').onclick = safe(() => trDeleteSaved());
$('tr-saved-export').onclick = safe(() => trExportSaved());
$('tr-saved-import').onclick = safe(() => trImportSaved());

/* ------------------------------------------------------------- Halaman Pemetaan Tersimpan */
const mp = { list: [], id: null };
const getModeLabels = () => ({
  column: L('1 kolom', '1 column'),
  concat: L('Gabung kolom', 'Concat columns'),
  constant: L('Nilai tetap', 'Constant'),
  null: 'NULL',
  expr: L('Ekspresi SQL', 'SQL expression'),
  lookup: 'Lookup',
  valuemap: L('Ganti nilai', 'Value map'),
  firstfilled: L('Kolom terisi pertama', 'First filled column'),
});
const connName = (id) => conns.find((c) => c.id === id)?.name;

/** Ringkasan sumber satu kolom tujuan (HTML aman). */
function mapSource(m) {
  const tfLabels = Object.fromEntries(getTransforms());
  const code = (t) => `<span class="mono">${esc(t)}</span>`;
  const src = (m.sources || []).map(code).join(' + ') || '<span class="muted">—</span>';
  const bits = [];
  switch (m.mode) {
    case 'column': bits.push(`← ${src}`); break;
    case 'concat': bits.push(`← ${src}`, `<span class="hint">${esc(L('pemisah', 'separator'))} ${code(JSON.stringify(m.separator ?? ''))}</span>`); break;
    case 'constant': bits.push(`= ${code(JSON.stringify(m.constant ?? ''))}`); break;
    case 'null': bits.push('<span class="muted">NULL</span>'); break;
    case 'expr': bits.push(`= ${code(m.expr || '—')}`); break;
    case 'lookup': {
      const steps = (m.lookup || []).map((s) => `${s.side === 'tgt' ? L('DB tujuan', 'Target DB') : L('DB asal', 'Source DB')} ${code(`${s.table}.${(s.match_cols || []).join('+')}`)} → ${code(s.result_col)}`);
      bits.push(`${src} ⇒ ${steps.join(' ⇒ ') || '—'}`);
      break;
    }
    case 'valuemap': {
      const vm = m.value_map || [];
      const shown = vm.slice(0, 4).map((e) => `${code(e.from === '' ? L('(kosong)', '(empty)') : e.from)}→${e.to == null ? 'NULL' : code(e.to)}`).join(', ');
      bits.push(`← ${src}`, `<span class="hint">${fmt(vm.length)} ${esc(L('pasangan:', 'pairs:'))} ${shown}${vm.length > 4 ? ', …' : ''}</span>`);
      break;
    }
    case 'firstfilled': {
      const vm = m.value_map || [];
      bits.push(`${esc(L('kolom terisi pertama:', 'first filled column:'))} ${(m.sources || []).map(code).join(' › ')}`);
      if (vm.length) bits.push(`<span class="hint">label: ${vm.map((e) => `${code(e.from)}→${code(e.to)}`).join(', ')}</span>`);
      if ((m.conflict_rules || []).length) bits.push(`<span class="hint">${esc(L('bila bentrok:', 'on conflict:'))} ${m.conflict_rules.map((r) => `${r.cols.join('+')}→${code(r.pick)}`).join(', ')}</span>`);
      bits.push(`<span class="hint">${esc(m.on_conflict === 'first' ? L('pakai yang pertama', 'use first') : L('blokir bila bentrok', 'block on conflict'))}</span>`);
      break;
    }
    default: bits.push(`<span class="muted">${esc(m.mode || '—')}</span>`);
  }
  const tags = [];
  if (m.match_mode === 'exact') tags.push(L('persis', 'exact'));
  if (['lookup', 'valuemap'].includes(m.mode) && m.empty_as_null) tags.push(L('kosong → NULL', 'empty → NULL'));
  if (m.mode === 'lookup' || m.mode === 'valuemap') tags.push({ error: L('blokir bila tak ketemu', 'block when missing'), null: L('tak ketemu → NULL', 'missing → NULL'), keep: L('tak terdaftar dibiarkan', 'keep unmapped') }[m.on_missing || 'error'] || '');
  if (m.on_overflow === 'null') tags.push(L('terlalu panjang → NULL', 'overflow → NULL'));
  if (m.on_overflow === 'truncate' || (m.transforms || []).includes('truncate_len')) tags.push(L('terlalu panjang → potong', 'overflow → truncate'));
  if (m.if_null != null) tags.push(`${L('bila kosong →', 'if empty →')} ${JSON.stringify(m.if_null)}`);
  if (m.skip_bad) tags.push(L('lewati baris bermasalah', 'skip failing rows'));
  for (const t of (m.transforms || []).filter((x) => x !== 'truncate_len')) tags.push(tfLabels[t] || t);
  return `<div class="mp-src">${bits.join(' ')} ${tags.filter(Boolean).map((t) => `<span class="badge">${esc(t)}</span>`).join('')}</div>`;
}

function mapsFiltered() {
  const qv = $('maps-filter').value.toLowerCase().trim();
  if (!qv) return mp.list;
  return mp.list.filter((x) => [x.name, x.src_db, x.src_table, x.tgt_db, x.tgt_table, connName(x.src_conn), connName(x.tgt_conn)]
    .some((v) => (v || '').toLowerCase().includes(qv)));
}

function renderMapList() {
  const list = mapsFiltered();
  $('maps-list').innerHTML = list.length ? list.map((x) => `
    <div class="item ${x.id === mp.id ? 'active' : ''}" data-id="${esc(x.id)}"><div class="grow">
      <div class="t">${esc(x.name)}</div>
      <div class="s">${esc([x.src_table, x.tgt_table].filter(Boolean).join(' → '))} · ${fmt((x.mappings || []).length)} ${esc(L('kolom', 'columns'))}</div>
      <div class="s">${esc(x.updated || '')}</div>
    </div></div>`).join('') : `<div class="empty">${mp.list.length ? esc(tt('common.no_match', null, 'Tidak ada yang cocok.')) : esc(L('Belum ada pemetaan tersimpan. Simpan dari Transfer Kustom.', 'No saved mappings yet. Save one from Custom Transfer.'))}</div>`;
}

function renderMapView() {
  const x = mp.list.find((i) => i.id === mp.id);
  const box = $('maps-view');
  if (!x) { box.innerHTML = `<div class="card muted">${esc(tt('maps.empty', null, 'Pilih pemetaan di sebelah kiri.'))}</div>`; return; }
  const modeLabels = getModeLabels();
  const side = (conn, db, table) => {
    const n = connName(conn);
    return `${n ? esc(n) : `<span class="badge warn">${esc(L('koneksi tidak ditemukan', 'connection not found'))}</span>`} · <span class="mono">${esc(db || '—')}.${esc(table || '—')}</span>`;
  };
  const rows = (x.mappings || []).map((m) => `<tr>
      <td class="mono">${esc(m.target)}</td>
      <td><span class="badge">${esc(modeLabels[m.mode] || m.mode)}</span></td>
      <td>${mapSource(m)}</td></tr>`).join('');
  box.innerHTML = `<div class="card">
    <div class="mp-head">
      <div><h2>${esc(x.name)}</h2><div class="muted small">${esc(L('Diperbarui', 'Updated'))} ${esc(x.updated || '—')}</div></div>
      <div class="actions tight">
        <button class="btn primary" data-a="open">${esc(L('Buka di Transfer Kustom', 'Open in Custom Transfer'))}</button>
        <button class="btn" data-a="rename">${esc(L('Ganti nama', 'Rename'))}</button>
        <button class="btn ghost" data-a="export">${esc(tt('common.export', null, 'Ekspor…'))}</button>
        <button class="btn danger ghost" data-a="delete">${esc(tt('common.delete', null, 'Hapus'))}</button>
      </div>
    </div>
    <dl class="mp-meta">
      <dt>${esc(L('Asal', 'Source'))}</dt><dd>${side(x.src_conn, x.src_db, x.src_table)}${(x.joins || []).map((j) => ` <span class="badge acc">${esc(j.kind || 'LEFT')} JOIN ${esc(j.table)} AS ${esc(j.alias)}</span>`).join('')}</dd>
      <dt>${esc(L('Tujuan', 'Target'))}</dt><dd>${side(x.tgt_conn, x.tgt_db, x.tgt_table)}</dd>
      <dt>${esc(tt('tr.mode_lbl', null, 'Mode tulis'))}</dt><dd>${esc(x.write_mode || 'INSERT')}${x.truncate_first ? L(' · kosongkan tujuan dulu', ' · truncate target first') : ''}${x.atomic === false ? L(' · non-atomik', ' · non-atomic') : L(' · atomik', ' · atomic')} · batch ${fmt(x.batch_size || 1000)}${x.limit ? ` · ${L('batas', 'limit')} ${fmt(x.limit)} ${L('baris', 'rows')}` : ''}</dd>
      <dt>${esc(tt('tr.where_lbl', null, 'Filter baris'))}</dt><dd>${x.where_clause ? `<span class="mono">${esc(x.where_clause)}</span>` : `<span class="muted">${esc(L('tanpa filter', 'no filter'))}</span>`}</dd>
    </dl>
    <h3>${fmt((x.mappings || []).length)} ${esc(L('kolom tujuan', 'target columns'))}</h3>
    <div class="table-wrap" style="max-height:480px"><table>
      <thead><tr><th>${esc(tt('tr.col_tgt', null, 'Kolom tujuan'))}</th><th>${esc(L('Cara mengisi', 'Mode'))}</th><th>${esc(L('Sumber & opsi', 'Source & options'))}</th></tr></thead>
      <tbody>${rows || `<tr><td colspan="3" class="muted">${esc(L('Tidak ada kolom.', 'No columns.'))}</td></tr>`}</tbody>
    </table></div></div>`;
}

async function loadMaps() {
  mp.list = await api('transfer_saved_list');
  if (mp.id && !mp.list.some((x) => x.id === mp.id)) mp.id = null;
  renderMapList();
  renderMapView();
}

async function mapsAfterChange() {
  await loadMaps();
  await trLoadSavedList(); // pilihan di halaman Transfer Kustom ikut diperbarui
}

async function mapRename(x) {
  const ok = await dialog({
    title: L('Ganti nama pemetaan', 'Rename mapping'),
    body: `<label>${esc(L('Nama baru', 'New name'))}<input id="mpr-name" value="${esc(x.name)}" maxlength="120"></label>
      <p class="hint">${esc(L('Hanya namanya yang berubah; isi pemetaan tetap.', 'Only the display name changes; mapping contents stay intact.'))}</p>`,
    yes: tt('common.save', null, 'Simpan'),
  });
  if (!ok) return;
  const name = $('mpr-name').value.trim();
  if (!name) throw L('Nama pemetaan wajib diisi.', 'Mapping name is required.');
  if (name === x.name) return;
  const r = await api('transfer_saved_rename', { id: x.id, name });
  await mapsAfterChange();
  toast(L(`Diganti nama menjadi "${r.name}".`, `Renamed to "${r.name}".`), 'ok');
}

async function mapDelete(x) {
  const ok = await dialog({
    title: L('Hapus pemetaan tersimpan?', 'Delete saved mapping?'),
    body: `<p>${L(`Pemetaan <b>${esc(x.name)}</b> (${esc(x.src_table)} → ${esc(x.tgt_table)}, ${fmt((x.mappings || []).length)} kolom) dihapus dari daftar. Database tidak terpengaruh. Pemetaan yang sudah diekspor ke file tidak ikut terhapus.`, `Mapping <b>${esc(x.name)}</b> (${esc(x.src_table)} → ${esc(x.tgt_table)}, ${fmt((x.mappings || []).length)} columns) will be removed. Exported files and databases are untouched.`)}</p>`,
    yes: tt('common.delete', null, 'Hapus'),
    danger: true,
  });
  if (!ok) return;
  await api('transfer_saved_delete', { id: x.id });
  if (mp.id === x.id) mp.id = null;
  await mapsAfterChange();
  toast(L(`Pemetaan "${x.name}" dihapus.`, `Mapping "${x.name}" deleted.`), 'info');
}

$('maps-list').addEventListener('click', (e) => {
  const it = e.target.closest('.item');
  if (!it) return;
  mp.id = it.dataset.id;
  renderMapList();
  renderMapView();
});
$('maps-filter').addEventListener('input', renderMapList);
$('maps-refresh').onclick = (e) => busy(e.currentTarget, loadMaps);
$('maps-view').addEventListener('click', (e) => {
  const btn = e.target.closest('button[data-a]');
  const x = mp.list.find((i) => i.id === mp.id);
  if (!btn || !x) return;
  const a = btn.dataset.a;
  if (a === 'rename') safe(() => mapRename(x))();
  else if (a === 'delete') safe(() => mapDelete(x))();
  else if (a === 'export') safe(async () => { await trLoadSavedList(); await trExportSaved(x.id); })();
  else if (a === 'open') safe(async () => { await trLoadSavedList(); await go('transfer'); await trOpenSaved(x.id); })();
});
$('maps-export').onclick = safe(async () => { await trLoadSavedList(); await trExportSaved(mp.id || ''); });
$('maps-import').onclick = safe(async () => { await trImportSaved(); await loadMaps(); });

/* ------------------------------------------------------------- Batch Pipeline */
const pl = { list: [], id: null, draft: null, preflight: null, preflightSnap: '' };
const plNewDraft = () => ({ id: '', name: '', description: '', stop_on_error: true, steps: [] });
const plSnapDraft = (d = pl.draft) => JSON.stringify({
  stop_on_error: !!d?.stop_on_error,
  steps: (d?.steps || []).map((s) => ({ mapping_id: s.mapping_id, enabled: !!s.enabled })),
});

function plInvalidatePreflight() {
  pl.preflight = null;
  pl.preflightSnap = '';
  if ($('pl-run')) $('pl-run').disabled = true;
  if ($('pl-run-hint')) {
    const act = (pl.draft?.steps || []).filter((s) => s.enabled).length;
    $('pl-run-hint').textContent = act
      ? L(`${act} langkah aktif siap divalidasi. Klik Validasi Semua Langkah sebelum menjalankan.`, `${act} active step(s) ready to validate. Click Validate All Steps before running.`)
      : L('Tambahkan minimal satu pemetaan lalu klik Validasi Semua Langkah.', 'Add at least one saved mapping then click Validate All Steps.');
  }
}

function plFillAddSelect() {
  const sel = $('pl-add-sel');
  if (!sel) return;
  const prev = sel.value;
  sel.innerHTML = `<option value="">${esc(L(`— Pilih pemetaan tersimpan (${tr.saved.length}) —`, `— Select saved mapping (${tr.saved.length}) —`))}</option>` +
    tr.saved.map((x) => {
      const pair = [x.src_table, x.tgt_table].filter(Boolean).join(' → ');
      return `<option value="${esc(x.id)}">${esc(x.name)}${pair ? ` (${esc(pair)} · ${fmt((x.mappings || []).length)} ${L('kol', 'cols')})` : ''}</option>`;
    }).join('');
  if (prev && [...sel.options].some((o) => o.value === prev)) sel.value = prev;
  syncCombo(sel);
}

function plRenderList() {
  const qv = ($('pl-filter')?.value || '').toLowerCase().trim();
  const list = pl.list.filter((x) => !qv || [x.name, x.description].some((v) => (v || '').toLowerCase().includes(qv)));
  $('pl-list').innerHTML = list.length ? list.map((x) => `
    <div class="item ${x.id === pl.id ? 'active' : ''}" data-pl-id="${esc(x.id)}"><div class="grow">
      <div class="t">${esc(x.name)}</div>
      <div class="s">${fmt((x.steps || []).filter((s) => s.enabled).length)}/${fmt((x.steps || []).length)} ${esc(L('langkah aktif', 'active steps'))} · ${esc(x.stop_on_error ? L('berhenti bila error', 'stop on error') : L('lanjut bila error', 'continue on error'))}</div>
      <div class="s">${esc(x.updated || '')}</div>
    </div></div>`).join('') : `<div class="empty">${pl.list.length ? esc(tt('common.no_match', null, 'Tidak ada yang cocok.')) : L('Belum ada pipeline.<br>Isi di kanan lalu klik <b>Simpan</b>.', 'No pipelines yet.<br>Configure on the right and click <b>Save</b>.')}</div>`;
}

function plRenderSteps(pf = pl.preflight) {
  if (!pl.draft) pl.draft = plNewDraft();
  const byId = Object.fromEntries(tr.saved.map((m) => [m.id, m]));
  const pfSteps = pf?.steps || [];
  const list = $('pl-steps');
  if (!pl.draft.steps.length) {
    list.innerHTML = `<div class="empty" style="border:1px dashed var(--line);border-radius:8px">${L('Belum ada langkah.<br>Pilih pemetaan di atas lalu klik <b>+ Tambah</b> atau <b>＋ Tambah semua</b>.', 'No steps yet.<br>Select a mapping above and click <b>+ Add</b> or <b>＋ Add all</b>.')}</div>`;
    return;
  }
  const stBadge = {
    siap: `<span class="badge ok">${esc(L('SIAP', 'READY'))}</span>`,
    peringatan: `<span class="badge warn">${esc(L('PERINGATAN', 'WARNING'))}</span>`,
    error: '<span class="badge err">ERROR</span>',
    hilang: `<span class="badge err">${esc(L('HILANG', 'MISSING'))}</span>`,
    nonaktif: `<span class="badge">${esc(L('NONAKTIF', 'DISABLED'))}</span>`,
    dibatalkan: `<span class="badge warn">${esc(L('DIBATALKAN', 'CANCELED'))}</span>`,
  };
  list.innerHTML = pl.draft.steps.map((s, idx) => {
    const m = byId[s.mapping_id];
    const p = pfSteps[idx];
    const cls = [!s.enabled ? 'disabled' : '', p && !p.can_run ? 'st-err' : p && s.enabled ? 'st-ok' : ''].filter(Boolean).join(' ');
    const pair = m ? `${m.src_db}.${m.src_table} → ${m.tgt_db}.${m.tgt_table}` : L('pemetaan tidak ditemukan', 'mapping not found');
    const wm = m?.write_mode || 'INSERT';
    return `<div class="pl-step ${cls}" data-pl-i="${idx}">
      <span class="pl-num">${idx + 1}</span>
      <input type="checkbox" data-pl-en="${idx}" ${s.enabled ? 'checked' : ''} title="${esc(L('Aktifkan/nonaktifkan langkah ini', 'Enable/disable this step'))}">
      <div class="grow">
        <div class="t">
          <span>${esc(m?.name || s.mapping_id)}</span>
          <span class="badge">${esc(wm)}</span>
          ${m?.truncate_first ? '<span class="badge err">TRUNCATE</span>' : ''}
          ${p ? (stBadge[p.status] || '') : (!m ? `<span class="badge err">${esc(L('HILANG', 'MISSING'))}</span>` : '')}
        </div>
        <div class="s">${esc(pair)}${m ? ` · ${fmt((m.mappings || []).length)} ${esc(L('kolom', 'columns'))}` : ''}</div>
        ${p?.message ? `<div class="pl-msg ${p.can_run ? 'muted' : 'danger-text'}">${esc(p.message)}</div>` : ''}
      </div>
      <div class="actions tight">
        <button class="btn icon ghost" type="button" data-pl-up="${idx}" ${idx === 0 ? 'disabled' : ''} title="${esc(L('Naikkan urutan', 'Move up'))}">↑</button>
        <button class="btn icon ghost" type="button" data-pl-dn="${idx}" ${idx === pl.draft.steps.length - 1 ? 'disabled' : ''} title="${esc(L('Turunkan urutan', 'Move down'))}">↓</button>
        <button class="btn small ghost" type="button" data-pl-open="${esc(s.mapping_id)}" ${m ? '' : 'disabled'} title="${esc(L('Buka di Transfer Kustom', 'Open in Custom Transfer'))}">${esc(L('Buka', 'Open'))}</button>
        <button class="btn icon danger ghost" type="button" data-pl-rm="${idx}" title="${esc(L('Hapus dari pipeline', 'Remove from pipeline'))}">✕</button>
      </div>
    </div>`;
  }).join('');
}

function plRenderEditor() {
  if (!pl.draft) pl.draft = plNewDraft();
  const isNew = !pl.draft.id;
  $('pl-form-title').textContent = isNew ? tt('pipeline.form_new', null, 'Pipeline Baru') : tt('conn.form_edit', { name: pl.draft.name }, `Edit: ${pl.draft.name}`);
  $('pl-name').value = pl.draft.name || '';
  $('pl-desc').value = pl.draft.description || '';
  $('pl-stop-err').checked = pl.draft.stop_on_error !== false;
  $('pl-dup').hidden = $('pl-del').hidden = isNew;
  plRenderSteps();
  plInvalidatePreflight();
}

function plSelect(id) {
  const found = pl.list.find((x) => x.id === id);
  pl.id = found ? found.id : null;
  pl.draft = found ? clone(found) : plNewDraft();
  $('pl-result').innerHTML = '';
  plRenderList();
  plRenderEditor();
}

async function loadPipelines() {
  [pl.list] = await Promise.all([api('pipeline_list'), trLoadSavedList()]);
  plFillAddSelect();
  if (pl.id && pl.list.some((x) => x.id === pl.id)) {
    pl.draft = clone(pl.list.find((x) => x.id === pl.id));
  } else if (!pl.draft || (pl.draft.id && !pl.list.some((x) => x.id === pl.draft.id))) {
    const first = pl.list[0] || null;
    pl.id = first?.id || null;
    pl.draft = first ? clone(first) : plNewDraft();
  }
  plRenderList();
  plRenderEditor();
}

async function plSave() {
  if (!pl.draft) pl.draft = plNewDraft();
  pl.draft.name = $('pl-name').value.trim();
  pl.draft.description = $('pl-desc').value.trim();
  pl.draft.stop_on_error = $('pl-stop-err').checked;
  const saved = await api('pipeline_save', { pipeline: pl.draft });
  pl.id = saved.id;
  pl.draft = clone(saved);
  pl.list = await api('pipeline_list');
  plRenderList();
  $('pl-form-title').textContent = tt('conn.form_edit', { name: saved.name }, `Edit: ${saved.name}`);
  $('pl-dup').hidden = $('pl-del').hidden = false;
  toast(L(`Pipeline "${saved.name}" disimpan (${saved.steps.length} langkah).`, `Pipeline "${saved.name}" saved (${saved.steps.length} steps).`), 'ok');
}

/** Hasil validasi banyak langkah. `target` bukan #pl-result (Data Transfer): tanpa tombol pemetaan, dengan daftar temuan. */
function plRenderPreflightResult(r, target = $('pl-result')) {
  const multi = target !== $('pl-result');
  const cls = r.can_run ? (r.steps.some((s) => s.warnings > 0) ? 'warn' : 'ok') : 'err';
  const rows = r.steps.map((s) => {
    const sc = s.status === 'siap' ? 'ok' : s.status === 'peringatan' || s.status === 'dibatalkan' ? 'warn' : s.status === 'nonaktif' ? '' : 'err';
    const fixBtn = !multi && !s.can_run && s.status !== 'hilang'
      ? ` <button class="btn small" type="button" data-pl-open="${esc(s.mapping_id)}">${esc(L('Perbaiki →', 'Fix →'))}</button>`
      : '';
    return `<tr>
      <td class="num">${s.index}</td>
      <td><b>${esc(s.mapping_name)}</b><div class="small muted mono">${esc(s.source || '—')} → ${esc(s.target || '—')}</div></td>
      <td><span class="badge ${sc}">${esc(s.status.toUpperCase())}</span></td>
      <td class="num">${s.source_rows != null ? fmt(s.source_rows) : '—'}</td>
      <td class="small">${esc(s.message)}${fixBtn}</td>
    </tr>`;
  }).join('');
  const issues = multi ? r.steps.flatMap((s) => (s.issues || []).map((i) => ({ ...i, object: i.object.startsWith(s.target.split('.').pop()) ? i.object : `${s.mapping_name} · ${i.object}` }))) : [];
  target.innerHTML = `
    <div class="card">
      <div class="verdict ${cls}">
        <div class="big">${esc(r.can_run ? L(`✓ ${r.ready_steps} langkah siap dijalankan`, `✓ ${r.ready_steps} step(s) ready to run`) : L(`✕ ${r.failed_steps} langkah bermasalah`, `✕ ${r.failed_steps} step(s) have errors`))}</div>
        <div class="detail">${fmt(r.total_source_rows)} ${esc(L('total baris sumber', 'total source rows'))}${r.disabled_steps ? ` · ${r.disabled_steps} ${esc(L('nonaktif', 'disabled'))}` : ''}${r.total_excluded ? ` · ${fmt(r.total_excluded)} ${esc(L('baris dilewati (opsi lewati)', 'rows skipped (skip policy)'))}` : ''}</div>
      </div>
      <div class="table-wrap" style="max-height:380px"><table>
        <thead><tr><th>#</th><th>${esc(L('Langkah & Tabel', 'Step & Tables'))}</th><th>Status</th><th>${esc(L('Baris Sumber', 'Source Rows'))}</th><th>${esc(L('Keterangan', 'Details'))}</th></tr></thead>
        <tbody>${rows}</tbody>
      </table></div>
      ${issues.length ? issuesView(issues) : ''}
    </div>`;
}

function renderPipelineReport(r, target) {
  const vc = r.verdict === 'SELESAI' ? 'ok' : r.verdict === 'SEBAGIAN_GAGAL' || r.verdict === 'DIBATALKAN' ? 'warn' : 'err';
  const rows = (r.steps || []).map((s) => `<tr>
    <td class="num">${s.index}</td>
    <td><b>${esc(s.mapping_name)}</b><div class="small muted mono">${esc(s.source || '—')} → ${esc(s.target || '—')}</div></td>
    <td><span class="badge ${s.verdict === 'NONAKTIF' ? '' : verdictClass(s.verdict)}">${esc(getVerdictLabel(s.verdict))}</span></td>
    <td class="num">${fmt(s.rows_written)}</td>
    <td class="num">${s.duration_ms ? dur(s.duration_ms) : '—'}</td>
    <td class="small">${esc(s.message)}${s.rolled_back ? ' <span class="badge warn">ROLLBACK</span>' : ''}</td>
  </tr>`).join('');
  target.innerHTML = `
    <div class="card">
      <div class="verdict ${vc}">
        <div class="big">${esc(r.verdict)} — ${esc(r.pipeline_name)}</div>
        <div class="detail">${esc(r.summary)} · ${dur(r.duration_ms)}</div>
      </div>
      <div class="stats">
        <div class="stat"><div class="k">${esc(L('Berhasil', 'Succeeded'))}</div><div class="v">${fmt(r.succeeded)} / ${fmt(r.active_steps)}</div></div>
        <div class="stat ${r.failed ? 'warn' : ''}"><div class="k">${esc(L('Gagal', 'Failed'))}</div><div class="v">${fmt(r.failed)}</div></div>
        <div class="stat"><div class="k">${esc(L('Dilewati', 'Skipped'))}</div><div class="v">${fmt(r.skipped)}</div></div>
        <div class="stat"><div class="k">${esc(L('Total ditulis', 'Total written'))}</div><div class="v">${fmt(r.total_rows_written)}</div></div>
        <div class="stat"><div class="k">${esc(L('Durasi', 'Duration'))}</div><div class="v">${dur(r.duration_ms)}</div></div>
      </div>
      <div class="table-wrap" style="max-height:420px"><table>
        <thead><tr><th>#</th><th>${esc(L('Langkah & Tabel', 'Step & Tables'))}</th><th>${esc(L('Hasil', 'Result'))}</th><th>${esc(L('Ditulis', 'Written'))}</th><th>${esc(L('Durasi', 'Duration'))}</th><th>${esc(L('Keterangan', 'Details'))}</th></tr></thead>
        <tbody>${rows}</tbody>
      </table></div>
      <p class="hint" style="margin-top:10px">${esc(L('Laporan gabungan:', 'Combined report:'))} <span class="mono">${esc(r.report_path || '-')}</span></p>
    </div>`;
}

$('pl-filter').addEventListener('input', plRenderList);
$('pl-refresh').onclick = (e) => busy(e.currentTarget, loadPipelines);
$('pl-new').onclick = () => {
  pl.id = null;
  pl.draft = plNewDraft();
  $('pl-result').innerHTML = '';
  plRenderList();
  plRenderEditor();
  $('pl-name').focus();
};
$('pl-list').addEventListener('click', (e) => {
  const it = e.target.closest('[data-pl-id]');
  if (it) plSelect(it.dataset.plId);
});
$('pl-stop-err').addEventListener('change', () => {
  if (!pl.draft) return;
  pl.draft.stop_on_error = $('pl-stop-err').checked;
  plInvalidatePreflight();
});
$('pl-add-btn').onclick = () => {
  const id = $('pl-add-sel').value;
  if (!id) return fail(L('Pilih pemetaan tersimpan terlebih dahulu.', 'Select a saved mapping first.'));
  if (!pl.draft) pl.draft = plNewDraft();
  pl.draft.steps.push({ mapping_id: id, enabled: true });
  plInvalidatePreflight();
  plRenderSteps();
};
$('pl-add-all').onclick = () => {
  if (!tr.saved.length) return fail(L('Belum ada pemetaan tersimpan.', 'No saved mappings yet.'));
  if (!pl.draft) pl.draft = plNewDraft();
  const have = new Set(pl.draft.steps.map((s) => s.mapping_id));
  let added = 0;
  for (const m of tr.saved) {
    if (!have.has(m.id)) { pl.draft.steps.push({ mapping_id: m.id, enabled: true }); added++; }
  }
  if (!added) return toast(L('Semua pemetaan tersimpan sudah ada di pipeline ini.', 'All saved mappings are already in this pipeline.'));
  plInvalidatePreflight();
  plRenderSteps();
  toast(L(`${added} pemetaan ditambahkan ke pipeline.`, `Added ${added} mapping(s) to pipeline.`), 'ok');
};
$('pl-steps').addEventListener('change', (e) => {
  const en = e.target.closest('[data-pl-en]');
  if (!en || !pl.draft) return;
  pl.draft.steps[Number(en.dataset.plEn)].enabled = en.checked;
  plInvalidatePreflight();
  plRenderSteps();
});
const plOpenMapping = safe(async (id) => { await trLoadSavedList(); await go('transfer'); await trOpenSaved(id); });
$('pl-steps').addEventListener('click', (e) => {
  if (!pl.draft) return;
  const up = e.target.closest('[data-pl-up]');
  if (up) {
    const i = Number(up.dataset.plUp);
    if (i > 0) [pl.draft.steps[i - 1], pl.draft.steps[i]] = [pl.draft.steps[i], pl.draft.steps[i - 1]];
    plInvalidatePreflight();
    plRenderSteps();
    return;
  }
  const dn = e.target.closest('[data-pl-dn]');
  if (dn) {
    const i = Number(dn.dataset.plDn);
    if (i < pl.draft.steps.length - 1) [pl.draft.steps[i], pl.draft.steps[i + 1]] = [pl.draft.steps[i + 1], pl.draft.steps[i]];
    plInvalidatePreflight();
    plRenderSteps();
    return;
  }
  const rm = e.target.closest('[data-pl-rm]');
  if (rm) {
    pl.draft.steps.splice(Number(rm.dataset.plRm), 1);
    plInvalidatePreflight();
    plRenderSteps();
    return;
  }
  const op = e.target.closest('[data-pl-open]');
  if (op) plOpenMapping(op.dataset.plOpen);
});
$('pl-result').addEventListener('click', (e) => {
  const op = e.target.closest('[data-pl-open]');
  if (op) plOpenMapping(op.dataset.plOpen);
});
$('pl-save').onclick = (e) => busy(e.currentTarget, plSave);
$('pl-dup').onclick = () => {
  if (!pl.draft) return;
  pl.id = null;
  pl.draft.id = '';
  pl.draft.name = ($('pl-name').value.trim() || 'Pipeline') + L(' (salinan)', ' (copy)');
  plRenderList();
  plRenderEditor();
  toast(L('Salinan pipeline dibuat. Klik Simpan untuk menyimpannya.', 'Pipeline duplicated. Click Save to store it.'));
};
$('pl-del').onclick = () => busy($('pl-del'), async () => {
  if (!pl.draft?.id) return;
  const name = pl.draft.name;
  const ok = await dialog({
    title: L('Hapus pipeline?', 'Delete pipeline?'),
    body: `<p>${L(`Pipeline <b>${esc(name)}</b> dihapus dari daftar. Pemetaan tersimpan &amp; database tidak terpengaruh.`, `Pipeline <b>${esc(name)}</b> will be removed. Saved mappings &amp; databases are untouched.`)}</p>`,
    yes: tt('common.delete', null, 'Hapus'),
    danger: true,
  });
  if (!ok) return;
  await api('pipeline_delete', { id: pl.draft.id });
  pl.id = null;
  pl.draft = plNewDraft();
  $('pl-result').innerHTML = '';
  await loadPipelines();
  toast(L(`Pipeline "${name}" dihapus.`, `Pipeline "${name}" deleted.`), 'info');
});
$('pl-preflight').onclick = (e) => busy(e.currentTarget, async () => {
  if (!pl.draft?.steps.length) throw L('Tambahkan minimal satu pemetaan.', 'Add at least one mapping.');
  if (!pl.draft.steps.some((s) => s.enabled)) throw L('Aktifkan minimal satu langkah.', 'Enable at least one step.');
  showProgress(L('Validasi pipeline…', 'Validating pipeline…'), L('Memeriksa seluruh langkah aktif…', 'Checking all active steps…'));
  let r;
  try { r = await api('preflight_pipeline', { req: { steps: pl.draft.steps, deep: true } }); }
  finally { hideProgress(); }
  plRenderSteps(r);
  plRenderPreflightResult(r);
  if (r.can_run) {
    pl.preflight = r;
    pl.preflightSnap = plSnapDraft();
    $('pl-run').disabled = false;
    $('pl-run-hint').textContent = L(`Semua ${r.ready_steps} langkah aktif lolos validasi (${fmt(r.total_source_rows)} baris). Siap dijalankan.`, `All ${r.ready_steps} active steps passed validation (${fmt(r.total_source_rows)} rows). Ready to run.`);
  } else {
    plInvalidatePreflight();
    $('pl-run-hint').textContent = L(`${r.failed_steps} langkah bermasalah — perbaiki pemetaannya lalu validasi ulang.`, `${r.failed_steps} step(s) have errors — fix mappings then re-validate.`);
  }
  $('pl-result').scrollIntoView({ behavior: 'smooth', block: 'start' });
});
$('pl-run').onclick = async () => {
  if (!pl.preflight || pl.preflightSnap !== plSnapDraft()) {
    plInvalidatePreflight();
    return fail(L('Urutan/opsi pipeline berubah sejak validasi — validasi ulang dulu.', 'Pipeline order or options changed since validation — re-validate first.'));
  }
  const pf = pl.preflight;
  const name = $('pl-name').value.trim() || pl.draft?.name || 'Batch Pipeline';
  const stopErr = $('pl-stop-err').checked;
  const ackParts = [];
  if (pf.has_truncate) ackParts.push(L('tabel tujuan pada langkah bertanda TRUNCATE akan dikosongkan', 'target tables in TRUNCATE steps will be emptied'));
  if (pf.total_excluded) ackParts.push(L(`${fmt(pf.total_excluded)} baris bermasalah akan dilewati`, `${fmt(pf.total_excluded)} failing rows will be skipped`));
  const ok = await dialog({
    title: L(`Jalankan pipeline "${name}"?`, `Run pipeline "${name}"?`),
    body: `<ul>
      <li><b>${fmt(pf.active_steps)}</b> ${esc(L('langkah aktif', 'active steps'))} · ${esc(L('total', 'total'))} <b>${fmt(pf.total_source_rows)}</b> ${esc(L('baris sumber', 'source rows'))}</li>
      <li>${esc(L('Penanganan error:', 'Error handling:'))} <b>${esc(stopErr ? L('Berhenti di error pertama', 'Stop on first error') : L('Catat error & lanjut langkah berikutnya', 'Log error & continue next step'))}</b></li>
      ${pf.has_truncate ? `<li class="danger-text"><b>${esc(L('Ada langkah dengan opsi Kosongkan tabel tujuan (TRUNCATE).', 'One or more steps will TRUNCATE the target table.'))}</b></li>` : ''}
      ${pf.total_excluded ? `<li class="danger-text"><b>${esc(L(`Total ${fmt(pf.total_excluded)} baris dilewati`, `Total ${fmt(pf.total_excluded)} rows skipped`))}</b> ${esc(L('karena opsi lewati baris bermasalah.', 'due to skip-failing-rows option.'))}</li>` : ''}
    </ul>`,
    ack: ackParts.length ? L(`Saya paham ${ackParts.join(' dan ')}`, `I understand ${ackParts.join(' and ')}`) : null,
    yes: L('Jalankan Pipeline', 'Run Pipeline'),
    danger: pf.has_truncate,
  });
  if (!ok) return;
  showProgress(L('Menjalankan Batch Pipeline…', 'Running Batch Pipeline…'), L(`${pf.active_steps} langkah…`, `${pf.active_steps} steps…`));
  try {
    const r = await api('run_pipeline', {
      spec: {
        id: pl.draft.id || '',
        name,
        stop_on_error: stopErr,
        steps: pl.draft.steps,
        confirm_overwrite: !!pf.has_truncate,
        confirm_skip: (pf.total_excluded || 0) > 0,
      },
    });
    renderPipelineReport(r, $('pl-result'));
    plInvalidatePreflight();
    toast(r.ok ? L(`Pipeline "${r.pipeline_name}" selesai.`, `Pipeline "${r.pipeline_name}" completed.`) : L(`Pipeline selesai: ${r.verdict}.`, `Pipeline finished: ${r.verdict}.`), r.ok ? 'ok' : 'err');
  } catch (e) { fail(e); }
  finally { hideProgress(); }
};

/* ------------------------------------------------------------- Data Transfer (banyak tabel) */
// rows: { src, est, srcCols, tgt, cols: [{ target, target_type, required, source }], on, action }
const dt = { rows: [], tgtTables: [], pf: null, snap: '', seq: 0 };
const dtConn = () => ({ src_conn: $('dt-src').value, src_db: $('dt-src-db').value, tgt_conn: $('dt-tgt').value, tgt_db: $('dt-tgt-db').value });
const dtSpec = () => ({
  ...dtConn(),
  tables: dt.rows.filter((r) => r.on).map((r) => ({
    src_table: r.src, tgt_table: r.tgt, action: r.action,
    columns: r.cols.filter((c) => c.source).map((c) => ({ target: c.target, source: c.source })),
  })),
  fix_zero_dates: $('dt-zero').checked,
  stop_on_error: $('dt-stop').checked,
});
const dtActions = () => [
  ['append', tt('multi.act_append', null, 'Tambah data (INSERT)')],
  ['ignore', tt('multi.act_ignore', null, 'Tambah, lewati duplikat')],
  ['upsert', tt('multi.act_upsert', null, 'Tambah / perbarui (UPSERT)')],
  ['empty', tt('multi.act_empty', null, 'Kosongkan lalu isi')],
];
const dtFromPlan = (t) => ({ src: t.src_table, est: t.rows_estimate, srcCols: t.src_columns, tgt: t.tgt_table, cols: t.columns });

function dtInvalidate() {
  dt.pf = null;
  dt.snap = '';
  $('dt-run').disabled = true;
  $('dt-hint').textContent = tt('multi.hint', null, 'Validasi memeriksa seluruh isi data tanpa menulis apa pun. Tombol transfer aktif bila tidak ada error.');
}

function dtRender() {
  const q = $('dt-filter').value.toLowerCase().trim();
  const acts = dtActions();
  const list = dt.rows.map((r, i) => [r, i]).filter(([r]) => !q || r.src.toLowerCase().includes(q) || r.tgt.toLowerCase().includes(q));
  $('dt-rows').innerHTML = list.map(([r, i]) => {
    const used = r.cols.filter((c) => c.source).length;
    const miss = r.cols.filter((c) => c.required && !c.source).length;
    return `<tr data-i="${i}" data-name="${esc(r.src)}">
      <td><input type="checkbox" data-k="on" ${r.on ? 'checked' : ''} ${r.tgt ? '' : 'disabled'} aria-label="${esc(r.src)}"></td>
      <td><b>${esc(r.src)}</b> <span class="small muted">~${fmt(r.est)}</span></td>
      <td><select data-k="tgt"><option value="">${esc(L('— tidak ada yang cocok —', '— no match —'))}</option>${dt.tgtTables.map((t) => `<option ${t === r.tgt ? 'selected' : ''}>${esc(t)}</option>`).join('')}</select></td>
      <td><select data-k="action" ${r.tgt ? '' : 'disabled'}>${acts.map(([v, l]) => `<option value="${v}" ${v === r.action ? 'selected' : ''}>${esc(l)}</option>`).join('')}</select></td>
      <td>${r.tgt ? `<button class="btn small" type="button" data-k="cols">${used}/${r.cols.length} ✎</button>${miss ? ` <span class="badge warn">${esc(L(`${miss} wajib kosong`, `${miss} required empty`))}</span>` : ''}` : '—'}</td>
    </tr>`;
  }).join('') || `<tr><td colspan="5" class="muted small pad">${esc(dt.rows.length ? tt('common.no_match', null, 'Tidak ada yang cocok.') : L('Pilih koneksi & database sumber serta tujuan dulu.', 'Select the source and target connection & database first.'))}</td></tr>`;
  const on = dt.rows.filter((r) => r.on).length, can = dt.rows.filter((r) => r.tgt).length;
  $('dt-all').checked = on > 0 && on === can;
  $('dt-all').indeterminate = on > 0 && on < can;
  $('dt-count').textContent = dt.rows.length ? L(`${on} dari ${dt.rows.length} tabel dipilih`, `${on} of ${dt.rows.length} tables selected`) : '';
}

async function dtLoad() {
  const seq = ++dt.seq, c = dtConn();
  dt.rows = [];
  dt.tgtTables = [];
  dtInvalidate();
  $('dt-result').innerHTML = '';
  dtRender();
  if (Object.values(c).some((v) => !v)) return;
  $('dt-rows').innerHTML = `<tr><td colspan="5" class="muted small pad">${esc(L('Memasangkan tabel & kolom…', 'Matching tables & columns…'))}</td></tr>`;
  let p;
  try { p = await api('multi_plan', { req: c }); }
  catch (e) { if (seq === dt.seq) dtRender(); throw e; }
  if (seq !== dt.seq) return; // pilihan sudah berubah selama dimuat
  dt.tgtTables = p.tgt_tables;
  dt.rows = p.tables.map((t) => ({ ...dtFromPlan(t), on: !!t.tgt_table && t.columns.some((x) => x.source), action: 'append' }));
  dtRender();
}

async function dtSetTarget(r, tgt) {
  const seq = dt.seq;
  dtInvalidate();
  if (!tgt) Object.assign(r, { tgt: '', cols: [], on: false });
  else {
    const p = await api('multi_plan', { req: { ...dtConn(), tables: [{ src_table: r.src, tgt_table: tgt }] } });
    if (seq !== dt.seq) return;
    if (p.tables[0]) Object.assign(r, dtFromPlan(p.tables[0]), { on: !!p.tables[0].tgt_table });
  }
  dtRender();
}

async function dtEditCols(r) {
  const ok = await dialog({
    title: `${r.src} → ${r.tgt}`,
    wide: true,
    body: `<div class="table-wrap" style="max-height:420px"><table><thead><tr><th>${esc(L('Kolom tujuan', 'Target column'))}</th><th>${esc(L('Kolom sumber', 'Source column'))}</th></tr></thead><tbody>
      ${r.cols.map((c, i) => `<tr><td><b>${esc(c.target)}</b> <span class="small muted mono">${esc(c.target_type)}</span>${c.required ? ` <span class="badge warn">${esc(L('wajib', 'required'))}</span>` : ''}</td>
        <td><select data-dt-col="${i}"><option value="">${esc(L('— lewati —', '— skip —'))}</option>${r.srcCols.map((s) => `<option ${s === c.source ? 'selected' : ''}>${esc(s)}</option>`).join('')}</select></td></tr>`).join('')}
      </tbody></table></div>
      <p class="hint">${esc(L('Perlu gabung kolom, lookup, atau transformasi? Pakai Transfer Kustom untuk tabel itu.', 'Need to join columns, look up, or transform values? Use Custom Transfer for that table.'))}</p>`,
    yes: L('Terapkan', 'Apply'),
  });
  if (!ok) return;
  $$('#dialog-body [data-dt-col]').forEach((s) => { r.cols[Number(s.dataset.dtCol)].source = s.value; });
  dtInvalidate();
  dtRender();
}

for (const side of ['src', 'tgt']) {
  $(`dt-${side}`).addEventListener('change', safe(async () => {
    if (side === 'tgt') renderTgtWarn('dt-tgt-warn', $('dt-tgt').value);
    await fillDbSelect($(`dt-${side}`), $(`dt-${side}-db`));
    await dtLoad();
  }));
  $(`dt-${side}-db`).addEventListener('change', safe(dtLoad));
}
onConnRefresh(async (connId) => {
  const sides = ['src', 'tgt'].filter((s) => $(`dt-${s}`).value === connId);
  if (!sides.length) return;
  for (const s of sides) {
    const db = $(`dt-${s}-db`).value;
    await fillDbSelect($(`dt-${s}`), $(`dt-${s}-db`));
    keepSelected($(`dt-${s}-db`), db);
  }
  await dtLoad();
});
/** Isi daftar database bila koneksi sudah terpilih otomatis (nilai yang diingat) saat halaman dibuka. */
async function dtEnter() {
  renderTgtWarn('dt-tgt-warn', $('dt-tgt').value);
  let filled = false;
  for (const s of ['src', 'tgt']) {
    if ($(`dt-${s}`).value && !$(`dt-${s}-db`).options.length) { await fillDbSelect($(`dt-${s}`), $(`dt-${s}-db`)); filled = true; }
  }
  if (filled) await dtLoad(); else dtRender();
}

$('dt-filter').addEventListener('input', dtRender);
$('dt-all').addEventListener('change', () => {
  dt.rows.forEach((r) => { r.on = $('dt-all').checked && !!r.tgt; });
  dtInvalidate();
  dtRender();
});
$('dt-bulk').addEventListener('change', () => {
  const v = $('dt-bulk').value;
  $('dt-bulk').value = '';
  if (!v) return;
  dt.rows.filter((r) => r.on).forEach((r) => { r.action = v; });
  dtInvalidate();
  dtRender();
});
for (const id of ['dt-zero', 'dt-stop']) $(id).addEventListener('change', dtInvalidate);
$('dt-rows').addEventListener('change', safe(async (e) => {
  const r = dt.rows[Number(e.target.closest('tr')?.dataset.i)], k = e.target.dataset.k;
  if (!r) return;
  if (k === 'tgt') return dtSetTarget(r, e.target.value);
  if (k === 'on') r.on = e.target.checked;
  if (k === 'action') r.action = e.target.value;
  dtInvalidate();
  dtRender();
}));
$('dt-rows').addEventListener('click', safe(async (e) => {
  const b = e.target.closest('[data-k=cols]');
  if (b) await dtEditCols(dt.rows[Number(b.closest('tr').dataset.i)]);
}));

$('dt-preflight').onclick = (e) => busy(e.currentTarget, async () => {
  const spec = dtSpec(), snap = JSON.stringify(spec);
  if (Object.values(dtConn()).some((v) => !v)) throw L('Pilih koneksi & database sumber serta tujuan dulu.', 'Select the source and target connection & database first.');
  if (!spec.tables.length) throw L('Centang minimal satu tabel.', 'Select at least one table.');
  dtInvalidate();
  showProgress(L('Validasi tabel…', 'Validating tables…'), L('Memeriksa isi data seluruh tabel…', 'Checking the data of every table…'));
  let r;
  try { r = await api('preflight_multi', { spec }); }
  finally { hideProgress(); }
  plRenderPreflightResult(r, $('dt-result'));
  if (r.can_run && snap === JSON.stringify(dtSpec())) {
    dt.pf = r;
    dt.snap = snap;
    $('dt-run').disabled = false;
    $('dt-hint').textContent = L(`${r.ready_steps} tabel lolos validasi (${fmt(r.total_source_rows)} baris). Siap dijalankan.`, `${r.ready_steps} table(s) passed validation (${fmt(r.total_source_rows)} rows). Ready to run.`);
  }
  $('dt-result').scrollIntoView({ behavior: 'smooth', block: 'start' });
});

$('dt-run').onclick = async () => {
  const spec = dtSpec(), pf = dt.pf;
  if (!pf || dt.snap !== JSON.stringify(spec)) {
    dtInvalidate();
    return fail(L('Pilihan berubah sejak validasi — validasi ulang dulu.', 'The selection changed since validation — validate again first.'));
  }
  const src = connById(spec.src_conn), tgt = connById(spec.tgt_conn);
  const emptied = spec.tables.filter((t) => t.action === 'empty').map((t) => t.tgt_table);
  const ok = await dialog({
    title: L('Mulai data transfer?', 'Start data transfer?'),
    body: `<ul>
      <li>${esc(L('Dari', 'From'))} <b>${esc(src?.name)}</b> · <span class="mono">${esc(spec.src_db)}</span> <span class="badge ok">${esc(L('hanya dibaca', 'read-only'))}</span></li>
      <li>${esc(L('Ke', 'To'))} <b>${esc(tgt?.name)}</b> · <span class="mono">${esc(spec.tgt_db)}</span></li>
      <li><b>${fmt(spec.tables.length)}</b> ${esc(L('tabel', 'tables'))} · <b>${fmt(pf.total_source_rows)}</b> ${esc(L('baris · tiap tabel 1 transaksi + verifikasi checksum', 'rows · 1 transaction per table + checksum verification'))}</li>
      ${emptied.length ? `<li class="danger-text"><b>${esc(L('Isi tabel tujuan ini akan dihapus:', 'These target tables will be emptied:'))}</b> <span class="mono">${esc(emptied.join(', '))}</span></li>` : ''}
    </ul>`,
    ack: emptied.length ? L(`Saya paham isi ${emptied.length} tabel di ${spec.tgt_db} akan dihapus.`, `I understand the contents of ${emptied.length} table(s) in ${spec.tgt_db} will be deleted.`) : null,
    yes: tt('multi.run', null, '▶ Mulai Transfer'), danger: emptied.length > 0,
  });
  if (!ok) return;
  showProgress(L('Data transfer…', 'Transferring data…'));
  try {
    const r = await api('run_multi', { spec: { ...spec, confirm_overwrite: emptied.length > 0 } });
    renderPipelineReport(r, $('dt-result'));
    dropTableCache(spec.tgt_conn, spec.tgt_db);
    toast(r.ok ? L('Data transfer selesai.', 'Data transfer completed.') : L('Data transfer selesai dengan masalah — lihat hasil.', 'Data transfer finished with issues — see results.'), r.ok ? 'ok' : 'err');
  } catch (e) { fail(e); }
  finally { hideProgress(); dtInvalidate(); }
};

let lastPreflight = null;
function invalidatePreflight() {
  lastPreflight = null;
  $('tr-run').disabled = true;
  if ($('tr-st-run')) $('tr-st-run').disabled = true;
  $('tr-run-hint').textContent = L('Jalankan Validasi Penuh dulu. Tombol transfer aktif bila tidak ada error.', 'Run Full Validation first. Transfer unlocks once zero errors remain.');
  trRenderSticky();
}

async function preflight(deep, btn) {
  await busy(btn, async () => {
    const spec = buildSpec();
    if (!spec.mappings.length) throw L('Belum ada kolom yang dipetakan.', 'No columns mapped yet.');
    vmCheck();
    if (deep) showProgress(L('Validasi penuh…', 'Full validation…'), L('Menganalisis seluruh data sumber (NULL, panjang, tanggal 0000, angka)…', 'Analyzing all source rows (NULLs, lengths, 0000 dates, numeric)…'));
    let r;
    try { r = await api('preflight_transfer', { spec: { ...spec, confirm_overwrite: spec.truncate_first }, deep }); }
    finally { if (deep) hideProgress(); }
    const ne = r.issues.filter((i) => i.level === 'error').length;
    const nw = r.issues.filter((i) => i.level === 'warn').length;
    tr.issueCols = {};
    for (const iss of r.issues) {
      if (iss.level !== 'error' && iss.level !== 'warn') continue;
      const obj = String(iss.object || '');
      const col = obj.includes('.') ? obj.split('.').slice(1).join('.') : obj;
      if (!col) continue;
      if (iss.level === 'error' || tr.issueCols[col] !== 'error') tr.issueCols[col] = iss.level;
    }
    $$('#tr-mapping tr').forEach((row) => {
      const lv = tr.issueCols[row.dataset.name];
      row.classList.toggle('has-error', lv === 'error');
      row.classList.toggle('has-issue', lv === 'warn');
    });
    const mapped = tr.tgtCols.filter((t) => tr.map[t.name]?.mode).length;
    const missing = tr.tgtCols.filter((t) => isRequired(t) && !tr.map[t.name]?.mode).length;
    trUpdateChips(mapped, missing);
    trApplyMapFilter();
    $('tr-result').innerHTML = `
      <div class="card">
        <div class="verdict ${ne ? 'err' : nw ? 'warn' : 'ok'}">
          <div class="big">${esc(ne ? L(`✕ ${ne} error — transfer diblokir`, `✕ ${ne} error(s) — transfer blocked`) : deep ? L('✓ Lolos validasi', '✓ Passed validation') : L('Pratinjau (isi data belum dianalisis)', 'Preview (row data not yet analyzed)'))}</div>
          <div class="detail">${r.source_rows != null ? `${fmt(r.source_rows)} ${esc(L('baris akan ditransfer · ', 'rows to transfer · '))}` : ''}${esc(L('tujuan saat ini', 'current target'))} ${fmt(r.target_rows)} ${esc(L('baris', 'rows'))} · engine ${esc(r.src_engine)} → ${esc(r.tgt_engine)}</div>
        </div>
        ${issuesView(r.issues, { onFix: (i, id) => safe(() => trApplyFix(i, id))(), onGoto: trGoto })}
        ${r.rows_excluded ? `<div class="callout warn">${L(`↷ <b>${fmt(r.rows_excluded)} baris akan dilewati</b> karena bermasalah dan tidak dimigrasikan. Database asal tidak berubah.`, `↷ <b>${fmt(r.rows_excluded)} rows will be skipped</b> due to issues. Source database is untouched.`)} <button class="btn small ghost" type="button" id="tr-skip-csv">${esc(L('Simpan daftar (CSV)…', 'Save list (CSV)…'))}</button></div>` : ''}
        ${ffConflictsView(r)}
        <h3>${esc(L('Contoh hasil (10 baris pertama)', 'Sample output (first 10 rows)'))}</h3>
        <div class="table-wrap" style="max-height:300px"><table>
          <thead><tr>${r.sample_columns.map((c) => `<th>${esc(c)}</th>`).join('')}</tr></thead>
          <tbody>${r.sample_rows.map((row) => `<tr>${row.map((v) => v == null ? '<td class="null">NULL</td>' : `<td class="mono">${esc(v.length > 120 ? v.slice(0, 120) + '…' : v)}</td>`).join('')}</tr>`).join('') || `<tr><td colspan="${r.sample_columns.length}" class="muted">${esc(L('Tidak ada baris yang cocok dengan filter.', 'No rows match the filter.'))}</td></tr>`}</tbody>
        </table></div>
        <h3>${esc(L('SQL baca sumber', 'Source read SQL'))}</h3><div class="pre-wrap"><pre>${esc(r.select_sql)}</pre></div>
      </div>`;
    ffBindConflicts(r);
    if ($('tr-skip-csv')) $('tr-skip-csv').onclick = safe(() => trExportSkipped(buildSpec()));
    if (deep && r.can_run) {
      lastPreflight = { spec: JSON.stringify(spec), rows: r.source_rows, target: r.target_rows, excluded: r.rows_excluded || 0 };
      $('tr-run').disabled = false;
      $('tr-run-hint').textContent = L(`Validasi lolos (${fmt(r.source_rows)} baris). Transfer siap dijalankan.`, `Validation passed (${fmt(r.source_rows)} rows). Ready to run transfer.`);
      trRenderSticky(`<span class="badge ok">${esc(L(`✓ Lolos validasi (${fmt(r.source_rows)} baris)`, `✓ Validated (${fmt(r.source_rows)} rows)`))}</span>${nw ? ` <span class="badge warn">${nw} ${esc(L('peringatan', 'warnings'))}</span>` : ''}`);
    } else {
      invalidatePreflight();
      if (deep) {
        $('tr-run-hint').textContent = L('Perbaiki error di atas lalu validasi ulang.', 'Fix the errors above then re-validate.');
        trRenderSticky(`<span class="badge err">✕ ${ne} error</span>${nw ? ` <span class="badge warn">${nw} ${esc(L('peringatan', 'warnings'))}</span>` : ''} · ${esc(L('klik item di panel hasil untuk langsung melompat', 'click an issue below to jump to the column'))}`);
      }
    }
    $('tr-result').scrollIntoView({ behavior: 'smooth', block: 'start' });
  });
}
$('tr-st-save').onclick = () => $('tr-save').click();
$('tr-st-fast').onclick = () => $('tr-preview-fast').click();
$('tr-st-preview').onclick = () => $('tr-preview').click();
$('tr-st-run').onclick = () => $('tr-run').click();
$('tr-result').addEventListener('click', (e) => {
  if (e.target.closest('[data-skip-csv]') && tr.lastRunSpec) safe(() => trExportSkipped(tr.lastRunSpec))();
});
$('tr-preview-fast').onclick = (e) => preflight(false, e.currentTarget);
$('tr-preview').onclick = (e) => preflight(true, e.currentTarget);

$('tr-run').onclick = async () => {
  try { vmCheck(); } catch (e) { return fail(e); }
  const spec = buildSpec();
  if (!lastPreflight || lastPreflight.spec !== JSON.stringify(spec)) { invalidatePreflight(); return fail(L('Pengaturan berubah sejak validasi — validasi ulang dulu.', 'Settings changed since validation — re-validate first.')); }
  const modeText = { INSERT: L('INSERT (gagal bila duplikat)', 'INSERT (fail on duplicate)'), INSERT_IGNORE: L('INSERT IGNORE (duplikat dilewati)', 'INSERT IGNORE (skip duplicates)'), UPSERT: L('UPSERT (perbarui bila kunci sama)', 'UPSERT (update on matching key)') }[spec.write_mode];
  const ok = await dialog({
    title: L('Jalankan transfer?', 'Run transfer?'),
    body: `<ul>
      <li><span class="mono">${esc(spec.src_db)}.${esc(spec.src_table)}</span> → <span class="mono">${esc(spec.tgt_db)}.${esc(spec.tgt_table)}</span></li>
      <li>${fmt(lastPreflight.rows)} ${esc(L('baris', 'rows'))} · ${spec.mappings.length} ${esc(L('kolom', 'columns'))} · ${modeText}</li>
      <li>${spec.atomic ? esc(L('Atomik: bila gagal, semua perubahan di-ROLLBACK.', 'Atomic: on failure, all changes are ROLLED BACK.')) : L('<b>Non-atomik:</b> batch yang sudah masuk tetap tersimpan bila gagal di tengah.', '<b>Non-atomic:</b> committed batches stay if an error occurs mid-run.')}</li>
      ${spec.truncate_first ? `<li class="danger-text"><b>${esc(L(`${fmt(lastPreflight.target)} baris yang ada di tabel tujuan akan DIHAPUS lebih dulu.`, `${fmt(lastPreflight.target)} existing rows in target table will be DELETED first.`))}</b></li>` : ''}
      ${lastPreflight.excluded ? `<li class="danger-text"><b>${esc(L(`${fmt(lastPreflight.excluded)} baris dilewati`, `${fmt(lastPreflight.excluded)} rows skipped`))}</b> ${esc(L('karena bermasalah (tidak dimigrasikan; database asal tidak berubah).', 'due to issues (not migrated; source database untouched).'))}</li>` : ''}
    </ul>`,
    ack: [spec.truncate_first ? L(`isi ${spec.tgt_table} akan dihapus`, `${spec.tgt_table} contents will be wiped`) : '', lastPreflight.excluded ? L(`${fmt(lastPreflight.excluded)} baris tidak dimigrasikan`, `${fmt(lastPreflight.excluded)} rows will be skipped`) : '']
      .filter(Boolean).join(L(' dan ', ' and ')).replace(/^./, (c) => L(`Saya paham ${c}`, `I understand ${c}`)) || null,
    yes: L('Jalankan', 'Run'), danger: spec.truncate_first,
  });
  if (!ok) return;
  spec.confirm_overwrite = spec.truncate_first;
  spec.confirm_skip = lastPreflight.excluded > 0;
  tr.lastRunSpec = spec;
  showProgress(L('Transfer data…', 'Transferring data…'));
  try {
    const r = await api('run_transfer', { spec });
    renderTransferReport(r, $('tr-result'), { csvSpec: r.rows_excluded ? spec : null });
    invalidatePreflight();
    toast(r.error ? L('Transfer tidak selesai — lihat detail.', 'Transfer incomplete — see details.') : L(`Transfer selesai: ${getVerdictLabel(r.verdict)}.`, `Transfer completed: ${getVerdictLabel(r.verdict)}.`), r.error || verdictClass(r.verdict) === 'err' ? 'err' : 'ok');
  } catch (e) { fail(e); }
  finally { hideProgress(); }
};

function renderTransferReport(r, target, { csvSpec = null } = {}) {
  const cls = r.error ? (r.verdict === 'DIBATALKAN' ? 'warn' : 'err') : verdictClass(r.verdict);
  target.innerHTML = `
    <div class="card">
      <div class="verdict ${cls}">
        <div class="big">${esc(getVerdictLabel(r.verdict))}</div>
        <div class="detail">${esc(r.error || r.verdict_detail)}</div>
      </div>
      <div class="stats">
        <div class="stat"><div class="k">${esc(L('Baris sumber', 'Source rows'))}</div><div class="v">${fmt(r.rows_source)}</div></div>
        <div class="stat"><div class="k">${esc(L('Dibaca', 'Read'))}</div><div class="v">${fmt(r.rows_read)}</div></div>
        <div class="stat"><div class="k">${esc(L('Ditulis', 'Written'))}</div><div class="v">${fmt(r.rows_written)}</div></div>
        <div class="stat"><div class="k">${esc(L('Dilewati', 'Skipped'))}</div><div class="v">${fmt(r.rows_skipped)}</div></div>
        ${r.rows_excluded ? `<div class="stat warn"><div class="k">${esc(L('Dilewati (bermasalah)', 'Skipped (invalid)'))}</div><div class="v">${fmt(r.rows_excluded)}</div></div>` : ''}
        <div class="stat"><div class="k">${esc(L('Tujuan sebelum → sesudah', 'Target before → after'))}</div><div class="v">${fmt(r.target_before)} → ${fmt(r.target_after)}</div></div>
        <div class="stat"><div class="k">${esc(L('Durasi', 'Duration'))}</div><div class="v">${dur(r.duration_ms)}</div></div>
      </div>
      ${r.rolled_back ? `<div class="callout warn">${L('↩ <b>ROLLBACK</b> — tabel tujuan dikembalikan ke kondisi sebelum transfer. Tidak ada data yang berubah.', '↩ <b>ROLLBACK</b> — target table restored to pre-transfer state. No data was modified.')}</div>` : ''}
      ${r.columns?.length ? `<h3>${esc(L('Verifikasi checksum per kolom', 'Per-column checksum verification'))} ${r.row_checksum_match != null ? `· ${esc(L('checksum per baris', 'row checksum'))} <span class="badge ${r.row_checksum_match ? 'ok' : 'err'}">${esc(r.row_checksum_match ? L('COCOK', 'MATCH') : L('BEDA', 'DIFF'))}</span>` : ''} <a class="small" data-goto-help="verifikasi">${esc(L('apa artinya?', 'what is this?'))}</a></h3>
      <div class="table-wrap" style="max-height:320px"><table>
        <thead><tr><th>${esc(L('Kolom', 'Column'))}</th><th>${esc(L('Checksum sumber', 'Source checksum'))}</th><th>${esc(L('Checksum tujuan', 'Target checksum'))}</th><th>${esc(L('Hasil', 'Result'))}</th></tr></thead>
        <tbody>${r.columns.map((c) => `<tr><td class="mono">${esc(c.column)}</td><td class="mono">${esc(c.source)}</td><td class="mono">${esc(c.target)}</td>
          <td><span class="badge ${c.match ? 'ok' : c.type_converted ? 'warn' : 'err'}">${esc(c.match ? L('COCOK', 'MATCH') : c.type_converted ? L('KONVERSI TIPE', 'TYPE CONVERTED') : L('BEDA', 'DIFF'))}</span></td></tr>`).join('')}</tbody>
      </table></div>` : ''}
      ${r.rows_excluded && csvSpec ? `<div class="callout warn">↷ ${fmt(r.rows_excluded)} ${esc(L('baris tidak dimigrasikan karena bermasalah.', 'rows skipped due to issues.'))} <button class="btn small ghost" type="button" data-skip-csv>${esc(L('Simpan daftar (CSV)…', 'Save list (CSV)…'))}</button></div>` : ''}
      ${r.issues?.length ? `<h3>${esc(L('Temuan validasi', 'Validation issues'))}</h3>${issuesView(r.issues)}` : ''}
      <p class="hint" style="margin-top:10px">${esc(L('Laporan:', 'Report:'))} <span class="mono">${esc(r.report_path || '-')}</span></p>
    </div>`;
}

/* ------------------------------------------------------------- Export / Import database */
const dumpState = { autoPath: '', dir: '' };

/** Dialog file macOS (plugin dialog Tauri). null bila dibatalkan atau tidak tersedia (mis. bridge pengujian). */
async function nativeFileDialog(kind, options) {
  try {
    const r = await T.core.invoke('plugin:dialog|' + kind, { options });
    return Array.isArray(r) ? r[0] || null : r || null;
  } catch {
    toast(L('Dialog file tidak tersedia — ketik path file secara manual.', 'File dialog is unavailable — type the file path manually.'), 'err');
    return null;
  }
}

function dumpSetMode(mode) {
  $$('#dump-mode .seg-btn').forEach((b) => {
    const on = b.dataset.mode === mode;
    b.classList.toggle('active', on);
    b.setAttribute('aria-selected', String(on));
  });
  $('dump-export').hidden = mode !== 'export';
  $('dump-import').hidden = mode !== 'import';
  ls.set('dumpMode', mode);
}
$('dump-mode').addEventListener('click', (e) => { const b = e.target.closest('.seg-btn'); if (b) dumpSetMode(b.dataset.mode); });
dumpSetMode(ls.get('dumpMode') === 'import' ? 'import' : 'export');

const dumpExt = () => ($('dump-ex-gz').checked ? '.sql.gz' : '.sql');
const dumpStamp = () => { const d = new Date(), p = (n) => String(n).padStart(2, '0'); return `${d.getFullYear()}${p(d.getMonth() + 1)}${p(d.getDate())}_${p(d.getHours())}${p(d.getMinutes())}`; };
async function dumpSuggestPath() {
  const db = $('dump-ex-db').value;
  const cur = $('dump-ex-path').value.trim();
  if (!db || (cur && cur !== dumpState.autoPath)) return;   // path yang diketik/dipilih pengguna tidak ditimpa
  if (!dumpState.dir) dumpState.dir = await api('default_export_dir');
  if (!dumpState.dir) return;
  dumpState.autoPath = joinPath(dumpState.dir, `${db.replace(/[^\w.-]/g, '_')}_${dumpStamp()}${dumpExt()}`);
  $('dump-ex-path').value = dumpState.autoPath;
}

/** Teks & opsi khusus engine: export dan import bisa memakai koneksi berbeda (MariaDB/MySQL atau PostgreSQL). */
function dumpApplyEngine() {
  const exPg = isPgConn(connById($('dump-ex-conn').value)), imPg = isPgConn(connById($('dump-im-conn').value));
  const apply = (root, pg) => {
    root.querySelectorAll('[data-mysql-only]').forEach((el) => { el.hidden = pg; });
    root.querySelectorAll('[data-pg-only]').forEach((el) => { el.hidden = !pg; });
  };
  apply($('dump-export'), exPg);
  apply($('dump-import'), imPg);
  const lbl = $('dump-ex-objects').closest('label');
  lbl.title = exPg
    ? L('Tipe enum/domain & fungsi dulu, view & trigger paling akhir (trigger tidak menyala saat data dimuat).', 'Enum/domain types & functions first, views & triggers last (triggers do not fire while data loads).')
    : tt('dump.opt_objects_title', null, lbl.title);
  $('dump-im-db').placeholder = imPg
    ? L('schema tujuan — disarankan schema baru / kosong', 'target schema — a new / empty schema is recommended')
    : tt('dump.im_db_ph', null, 'disarankan database baru / kosong');
}
$('dump-im-conn').addEventListener('change', dumpApplyEngine);

$('dump-ex-conn').addEventListener('change', safe(async () => { await fillDbSelect($('dump-ex-conn'), $('dump-ex-db')); await dumpExDbChanged(); }));
$('dump-ex-db').addEventListener('change', safe(dumpExDbChanged));
async function dumpExDbChanged({ selected = [] } = {}) {
  dumpApplyEngine();
  const el = $('dump-ex-tables');
  if (!$('dump-ex-db').value) { el.innerHTML = `<div class="muted small pad">${esc(tt('dump.pick_db_first', null, 'Pilih database dulu.'))}</div>`; return; }
  el.innerHTML = `<div class="muted small pad">${esc(L('Memuat tabel…', 'Loading tables…'))}</div>`;
  const base = (await getTables($('dump-ex-conn').value, $('dump-ex-db').value)).filter((t) => t.table_type === 'BASE TABLE');
  checklist(el, base.map((t) => ({ value: t.name, label: t.name, hint: `${t.engine} · ~${fmt(t.rows_estimate)} · ${bytes(t.size_bytes)}` })), { placeholder: L('Cari tabel…', 'Search tables…'), selected });
  await dumpSuggestPath();
}
onConnRefresh(async (connId) => {
  if ($('dump-ex-conn').value === connId) {
    const db = $('dump-ex-db').value, keep = $('dump-ex-tables')._cl?.values() || [];
    await fillDbSelect($('dump-ex-conn'), $('dump-ex-db'));
    keepSelected($('dump-ex-db'), db);
    await dumpExDbChanged({ selected: keep });
  }
  if ($('dump-im-conn').value === connId) $('dump-im-conn').dispatchEvent(new Event('change'));
});
$('dump-ex-gz').addEventListener('change', () => {
  const inp = $('dump-ex-path'), v = inp.value.trim();
  if (!v) return;
  const base = v.replace(/\.sql(\.gz)?$/i, '');
  inp.value = base + dumpExt();
  if (v === dumpState.autoPath) dumpState.autoPath = inp.value;
});
$('dump-ex-browse').onclick = safe(async () => {
  const db = $('dump-ex-db').value || 'database';
  const cur = $('dump-ex-path').value.trim();
  const p = await nativeFileDialog('save', {
    title: L('Simpan export database', 'Save database export'),
    defaultPath: cur || `${db}_${dumpStamp()}${dumpExt()}`,
    filters: [{ name: L('File SQL', 'SQL File'), extensions: ['sql', 'gz'] }],
  });
  if (!p) return;
  $('dump-ex-gz').checked = /\.gz$/i.test(p);
  $('dump-ex-path').value = /\.sql(\.gz)?$/i.test(p) ? p : p.replace(/\.gz$/i, '') + dumpExt();
});

$('dump-ex-run').onclick = safe(async () => {
  const spec = {
    conn: $('dump-ex-conn').value, db: $('dump-ex-db').value, path: $('dump-ex-path').value.trim(),
    tables: $('dump-ex-tables')._cl?.values() || [],
    structure: $('dump-ex-structure').checked, data: $('dump-ex-data').checked, objects: $('dump-ex-objects').checked,
    owners: !!$('dump-ex-owner')?.checked, large_objects: !!$('dump-ex-lo')?.checked,
    verify: $('dump-ex-verify').checked, drop_tables: $('dump-ex-drop').checked, overwrite: false,
  };
  if (!spec.conn || !spec.db) return fail(L('Pilih koneksi & database sumber.', 'Select source connection & database.'));
  if (!spec.path) return fail(L('Isi lokasi file export (klik Pilih…).', 'Enter export file path (click Browse…).'));
  if (!spec.structure && !spec.data && !spec.objects) return fail(L('Pilih minimal satu isi file: struktur, data, atau objek program.', 'Select at least one content option: structure, data, or routines.'));
  for (;;) {
    showProgress(L('Export database…', 'Exporting database…'));
    try {
      const r = await api('export_db', { spec });
      renderDump(r, $('dump-ex-result'));
      toast(r.ok ? L('Export selesai.', 'Export completed.') : L('Export selesai dengan masalah — lihat hasil.', 'Export finished with issues — see results.'), r.ok ? 'ok' : 'err');
      return;
    } catch (e) {
      hideProgress();
      if (!String(e).startsWith('FILE_EXISTS')) throw e;
      const ok = await dialog({
        title: L('Timpa file yang sudah ada?', 'Overwrite existing file?'),
        body: `<p>${L(`File <span class="mono">${esc(spec.path)}</span> sudah ada. Isinya akan diganti setelah export berhasil.`, `File <span class="mono">${esc(spec.path)}</span> already exists. Contents will be replaced after export succeeds.`)}</p>`,
        yes: L('Timpa', 'Overwrite'), danger: true,
      });
      if (!ok) return;
      spec.overwrite = true;
    } finally { hideProgress(); }
  }
});

/* Import */
$('clone-tgt')?.addEventListener('change', () => renderTgtWarn('clone-tgt-warn', $('clone-tgt').value));
$('merge-tgt')?.addEventListener('change', () => renderTgtWarn('merge-tgt-warn', $('merge-tgt').value));

$('dump-im-conn').addEventListener('change', safe(async () => {
  renderTgtWarn('dump-im-warn', $('dump-im-conn').value);
  const dbs = await getDbs($('dump-im-conn').value);
  $('dump-im-dbs').innerHTML = dbs.map((d) => `<option value="${esc(d)}">`).join('');
}));
$('dump-im-browse').onclick = safe(async () => {
  const p = await nativeFileDialog('open', {
    title: L('Pilih file SQL', 'Choose SQL file'), multiple: false, directory: false,
    filters: [{ name: L('File SQL', 'SQL File'), extensions: ['sql', 'gz'] }],
  });
  if (!p) return;
  $('dump-im-path').value = p;
  $('dump-im-plan').innerHTML = '';
});
$('dump-im-path').addEventListener('input', () => { $('dump-im-plan').innerHTML = ''; });

function dumpImSpec() {
  const spec = {
    conn: $('dump-im-conn').value, db: $('dump-im-db').value.trim(), path: $('dump-im-path').value.trim(),
    create_db: $('dump-im-create').checked, stop_on_error: $('dump-im-stop').checked, confirm_destructive: false,
  };
  if (!spec.path) throw L('Pilih file SQL dulu.', 'Select a SQL file first.');
  if (!spec.conn) throw L('Pilih koneksi tujuan.', 'Select a target connection.');
  if (!spec.db) throw L('Isi nama database tujuan.', 'Enter target database name.');
  return spec;
}

async function dumpPreview(spec) {
  $('dump-im-plan').innerHTML = `<div class="card muted">${esc(L('Membaca file…', 'Reading file…'))}</div>`;
  try {
    const p = await api('import_preview', { spec });
    renderImportPlan(p, spec);
    return p;
  } catch (e) { $('dump-im-plan').innerHTML = ''; throw e; }
}

function renderImportPlan(p, spec) {
  const h = p.header;
  const stmts = (list) => `<div class="table-wrap" style="max-height:220px"><table>
    <thead><tr><th>${esc(L('Baris', 'Line'))}</th><th>Statement</th><th>${esc(L('Keterangan', 'Details'))}</th></tr></thead>
    <tbody>${list.map((s) => `<tr><td class="num">${fmt(s.line)}</td><td class="mono small" style="white-space:pre-wrap">${esc(s.sql)}</td><td class="small">${esc(s.message)}</td></tr>`).join('')}</tbody>
  </table></div>`;
  $('dump-im-plan').innerHTML = `
    <div class="card">
      <h3 style="margin-top:0">${esc(tt('dump.import_preview', null, 'Pratinjau file'))}</h3>
      <div class="stats">
        <div class="stat"><div class="k">${esc(L('Ukuran', 'Size'))}</div><div class="v">${bytes(p.bytes)}</div><div class="small muted">${esc(p.compressed ? 'gzip' : L('teks', 'plain'))}</div></div>
        <div class="stat"><div class="k">Statement</div><div class="v">${fmt(p.statements)}</div></div>
        <div class="stat"><div class="k">CREATE TABLE</div><div class="v">${fmt(p.creates)}</div></div>
        <div class="stat"><div class="k">${esc(L('Statement data', 'Data statements'))}</div><div class="v">${fmt(p.inserts)}</div></div>
        <div class="stat"><div class="k">${esc(L('Verifikasi', 'Verification'))}</div><div class="v">${p.verify_tables ? `${fmt(p.verify_tables)} ${esc(L('tabel', 'tables'))}` : '—'}</div><div class="small muted">${esc(p.verify_tables ? L('checksum tersedia', 'checksums present') : L('tidak ada checksum', 'no checksums'))}</div></div>
      </div>
      ${h ? `<p class="small">${esc(L('Export TautDB dari database', 'TautDB export from database'))} <span class="mono">${esc(h.db)}</span> · server ${esc(h.server)} · ${esc(h.created)}</p>`
    : `<p class="small muted">${esc(L('File dari alat lain: data tetap dimuat dengan strict mode, tetapi tidak bisa diverifikasi checksum.', 'External dump file: loaded with strict mode, but checksum verification is unavailable.'))}</p>`}
      <ul class="small">
        <li>${esc(L('Tujuan', 'Target'))} <span class="mono">${esc(spec.db)}</span>: ${p.target_exists ? (p.target_tables ? `<b class="danger-text">${esc(L(`sudah ada, berisi ${fmt(p.target_tables)} tabel`, `already exists with ${fmt(p.target_tables)} table(s)`))}</b>` : esc(L('sudah ada, kosong', 'already exists, empty'))) : spec.create_db ? esc(L('belum ada — akan dibuat', 'missing — will be created')) : `<b class="danger-text">${esc(L('belum ada', 'does not exist'))}</b> (${esc(L('centang "buat database"', 'check "Create database"'))})`}</li>
        ${p.conflicts.length ? `<li class="danger-text">${fmt(p.conflicts.length)} ${esc(L('tabel di file sudah ada di tujuan:', 'table(s) in file already exist in target:'))} <span class="mono">${esc(p.conflicts.slice(0, 15).join(', '))}${p.conflicts.length > 15 ? ', …' : ''}</span> — ${esc(L('CREATE TABLE akan gagal kecuali file memuat DROP TABLE.', 'CREATE TABLE will fail unless the dump includes DROP TABLE.'))}</li>` : ''}
      </ul>
      ${p.destructive_count ? `<h3><span class="badge err">${esc(L('BERISIKO', 'RISKY'))}</span> ${fmt(p.destructive_count)} ${esc(L('statement butuh konfirmasi', 'statement(s) require confirmation'))}</h3>${stmts(p.destructive)}` : ''}
      ${p.skipped_count ? `<h3><span class="badge info">${esc(L('DILEWATI', 'SKIPPED'))}</span> ${fmt(p.skipped_count)} ${esc(L('statement', 'statement(s)'))}</h3>${stmts(p.skipped)}` : ''}
    </div>`;
}

$('dump-im-preview').onclick = (e) => busy(e.currentTarget, async () => { await dumpPreview(dumpImSpec()); });

$('dump-im-run').onclick = (e) => busy(e.currentTarget, async () => {
  const spec = dumpImSpec();
  const p = await dumpPreview(spec);
  if (!p.target_exists && !spec.create_db) throw L(`Database ${spec.db} belum ada. Centang "Buat database bila belum ada".`, `Database ${spec.db} does not exist. Check "Create database if missing".`);
  const tgt = conns.find((c) => c.id === spec.conn);
  const risky = p.destructive_count > 0, notEmpty = p.target_tables > 0;
  const ok = await dialog({
    title: L('Mulai import?', 'Start import?'),
    body: `<ul>
      <li>${esc(L('File', 'File'))} <span class="mono">${esc(spec.path)}</span> (${bytes(p.bytes)}, ${fmt(p.statements)} statement)</li>
      <li>${esc(L('Ke', 'To'))} <b>${esc(tgt?.name || spec.conn)}</b> · <span class="mono">${esc(spec.db)}</span>${p.target_exists ? '' : esc(L(' (dibuat baru)', ' (created new)'))}</li>
      <li>${esc(spec.stop_on_error ? L('Berhenti di error pertama', 'Stop on first error') : L('Lanjut meski ada error (semua dicatat)', 'Continue on errors (all logged)'))}${p.verify_tables ? ` · ${fmt(p.verify_tables)} ${esc(L('tabel diverifikasi checksum', 'tables checksum verified'))}` : ''}</li>
      ${risky ? `<li class="danger-text"><b>${fmt(p.destructive_count)} ${esc(L('statement berisiko', 'risky statement(s)'))}</b> (DROP/TRUNCATE/…) ${esc(L('akan dijalankan.', 'will run.'))}</li>` : ''}
      <li class="${notEmpty ? 'danger-text' : ''}">${esc(isPgConn(tgt)
        ? (spec.stop_on_error ? L('Import berjalan dalam SATU transaksi: bila ada yang gagal, seluruhnya di-rollback dan schema tujuan tidak berubah.', 'The import runs in ONE transaction: if anything fails, it is all rolled back and the target schema is unchanged.')
          : L('Mode lanjut-saat-error tidak atomik: statement yang sudah berjalan tidak dibatalkan bila ada yang gagal.', 'Continue-on-error mode is non-atomic: committed statements are not rolled back if a later one fails.'))
        : L('Import tidak atomik: statement yang sudah berjalan tidak dibatalkan bila gagal di tengah.', 'Import is non-atomic: committed statements are not rolled back if a later one fails.'))}</li>
    </ul>`,
    ack: risky ? L(`Saya paham ${p.destructive_count} statement berisiko akan dijalankan di ${spec.db}.`, `I understand ${p.destructive_count} risky statement(s) will run on ${spec.db}.`)
      : notEmpty ? L(`Saya paham ${spec.db} sudah berisi ${p.target_tables} tabel.`, `I understand ${spec.db} already contains ${p.target_tables} table(s).`) : null,
    yes: tt('dump.import_run', null, 'Mulai Import'), danger: risky || notEmpty,
  });
  if (!ok) return;
  spec.confirm_destructive = risky;
  showProgress(L('Import database…', 'Importing database…'));
  try {
    const r = await api('import_db', { spec });
    renderDump(r, $('dump-im-result'));
    delete cache.dbs[spec.conn];
    dropTableCache(spec.conn, spec.db);
    toast(r.ok ? L('Import selesai.', 'Import completed.') : L('Import selesai dengan masalah — lihat hasil.', 'Import finished with issues — see results.'), r.ok ? 'ok' : 'err');
  } finally { hideProgress(); }
});

function renderDump(r, target) {
  const st = (s) => s === 'ok' ? 'ok' : s === 'dilewati' ? 'info' : s === 'peringatan' ? 'warn' : 'err';
  const isExport = r.kind === 'export';
  const title = isExport ? (r.ok ? L('✓ Export selesai', '✓ Export completed') : L('Export selesai dengan masalah', 'Export finished with issues'))
    : r.ok ? L('✓ Import selesai', '✓ Import completed') + (r.verified ? L(' & terverifikasi', ' & verified') : '') : L('Import selesai dengan masalah', 'Import finished with issues');
  const tables = isExport
    ? `<thead><tr><th>${esc(L('Tabel', 'Table'))}</th><th>Status</th><th>${esc(L('Baris', 'Rows'))}</th><th>${esc(L('Keterangan', 'Details'))}</th></tr></thead>
       <tbody>${r.tables.map((t) => `<tr><td class="mono">${esc(t.table)}</td><td><span class="badge ${st(t.status)}">${esc(t.status.toUpperCase())}</span></td>
         <td class="num">${fmt(t.rows)}</td><td class="small">${esc(t.message)}</td></tr>`).join('')}</tbody>`
    : `<thead><tr><th>${esc(L('Tabel', 'Table'))}</th><th>${esc(L('Verifikasi', 'Verification'))}</th><th>${esc(L('Baris', 'Rows'))}</th><th>${esc(L('Keterangan', 'Details'))}</th></tr></thead>
       <tbody>${r.tables.map((t) => `<tr><td class="mono">${esc(t.table)}</td>
         <td><span class="badge ${verdictClass(t.verdict)}">${esc(getVerdictLabel(t.verdict))}</span></td>
         <td class="num">${fmt(t.rows)}</td><td class="small">${esc(t.message)}</td></tr>`).join('')}</tbody>`;
  target.innerHTML = `
    <div class="card">
      <div class="verdict ${r.ok ? 'ok' : 'err'}">
        <div class="big">${title}</div>
        <div class="detail">${esc(r.summary)} · ${dur(r.duration_ms)}</div>
      </div>
      <p class="small">${esc(isExport ? L('File', 'File') : L('Dari file', 'From file'))}: <span class="mono">${esc(r.path)}</span>${r.bytes ? ` · ${bytes(r.bytes)}${r.compressed ? ' (gzip)' : ''}` : ''}
        · ${esc(isExport ? 'database' : L('ke', 'to'))} <span class="mono">${esc(r.db)}</span> (${esc(r.conn)})</p>
      ${r.issues.length ? issuesView(r.issues) : ''}
      ${r.errors?.length ? `<h3>${esc(L('Statement gagal', 'Failed statements'))} (${fmt(r.failed)})</h3>
      <div class="table-wrap" style="max-height:320px"><table>
        <thead><tr><th>${esc(L('Baris', 'Line'))}</th><th>Statement</th><th>Error</th></tr></thead>
        <tbody>${r.errors.map((x) => `<tr><td class="num">${fmt(x.line)}</td><td class="mono small" style="white-space:pre-wrap">${esc(x.sql)}</td><td class="small">${esc(x.message)}</td></tr>`).join('')}</tbody>
      </table></div>` : ''}
      ${r.tables.length ? `<h3>${esc(isExport ? L('Tabel', 'Tables') : L('Verifikasi tabel', 'Table verification'))}</h3><div class="table-wrap"><table>${tables}</table></div>` : ''}
      ${r.objects?.length ? `<h3>${esc(r.objects.some((o) => /^(ENUM|DOMAIN|MATERIALIZED VIEW)$/.test(o.verdict)) || r.objects.some((o) => o.verdict === 'TRIGGER' && o.table.includes('.')) ? L('Tipe, fungsi, view & trigger', 'Types, functions, views & triggers') : L('View, routine, trigger & event', 'Views, routines, triggers & events'))}</h3>
      <div class="table-wrap"><table>
        <thead><tr><th>${esc(L('Jenis', 'Type'))}</th><th>${esc(L('Nama', 'Name'))}</th><th>Status</th><th>${esc(L('Keterangan', 'Details'))}</th></tr></thead>
        <tbody>${r.objects.map((t) => `<tr><td><span class="badge">${esc(t.verdict)}</span></td><td class="mono">${esc(t.table)}</td>
          <td><span class="badge ${st(t.status)}">${esc(t.status.toUpperCase())}</span></td><td class="small">${esc(t.message)}</td></tr>`).join('')}</tbody>
      </table></div>` : ''}
      <p class="hint" style="margin-top:10px">${esc(L('Laporan:', 'Report:'))} <span class="mono">${esc(r.report_path || '-')}</span></p>
    </div>`;
}

/* ------------------------------------------------------------- Laporan */
const reportKind = (f) => {
  const k = f.startsWith('transfer_') ? ['TRANSFER', 'acc'] : f.startsWith('pipeline_') ? ['PIPELINE', 'acc'] : f.startsWith('multi_') ? ['DATA TRANSFER', 'acc']
    : f.startsWith('clone_') ? ['CLONE', 'ok'] : f.startsWith('merge_') ? [L('GABUNG', 'MERGE'), 'ok']
    : f.startsWith('audit_') ? ['AUDIT', 'info'] : f.startsWith('export_') ? ['EXPORT', 'info']
    : f.startsWith('import_') ? ['IMPORT', 'acc'] : ['', ''];
  return `<span class="badge ${k[1]}">${k[0]}</span>`;
};
const reportName = (f) => f.replace(/^(transfer|pipeline|multi|clone|merge|audit|export|import)_/, '').replace(/\.json$/, '');
let reportsAll = [];

async function loadReports() {
  $('reports-dir').textContent = 'Folder: ' + (await api('reports_dir'));
  reportsAll = await api('list_reports');
  renderReportList();
}
function renderReportList() {
  const qv = $('reports-filter').value.toLowerCase();
  const list = reportsAll.filter((r) => !qv || r.file.toLowerCase().includes(qv));
  $('reports-list').innerHTML = list.length ? list.map((r) => `
    <div class="item" data-f="${esc(r.file)}"><div class="grow">
      <div class="t">${reportKind(r.file)} ${esc(reportName(r.file))}</div>
      <div class="s">${esc(r.modified)} · ${bytes(r.size)}</div>
    </div></div>`).join('') : `<div class="empty">${esc(L('Belum ada laporan.', 'No reports yet.'))}</div>`;
  $$('.item', $('reports-list')).forEach((el) => el.onclick = () => openReport(el.dataset.f).catch(fail));
}
$('reports-filter').addEventListener('input', renderReportList);
$('reports-refresh').onclick = (e) => busy(e.currentTarget, loadReports);

async function openReport(file) {
  $$('.item', $('reports-list')).forEach((x) => x.classList.toggle('active', x.dataset.f === file));
  const r = await api('read_report', { file });
  const view = $('report-view');
  if (r.kind === 'transfer') renderTransferReport(r, view);
  else if (r.kind === 'pipeline' || r.kind === 'multi') renderPipelineReport(r, view);
  else if (r.kind === 'clone' || r.kind === 'merge') renderClone(r, view);
  else if (r.kind === 'audit') renderAudit(r, view);
  else if (r.kind === 'export' || r.kind === 'import') renderDump(r, view);
  else view.innerHTML = `<div class="card"><pre>${esc(JSON.stringify(r, null, 2))}</pre></div>`;
}

/* =====================================================================
   DB Designer
   ===================================================================== */
const dsNewDataGrid = (editing = false) => ({ editing, edits: {}, del: new Set(), added: [] });
const ds = {
  conn: '', db: '', table: null, meta: null, design: null, base: null, tab: 'cols',
  dataOffset: 0, dataSortCol: '', dataSortDir: '', dataFilterCol: '', dataFilterOp: 'contains', dataFilterVal: '',
  dataGrid: dsNewDataGrid(false), dataPage: null, dataCtx: null,
  dataTx: { active: false, session: 'ds-data', conn: '', db: '', table: '', applied: 0 },
  refCols: {}, metaCache: {}, kind: 'TABLE', obj: null, dbOpen: true,
};
const NUMERIC = ['TINYINT', 'SMALLINT', 'MEDIUMINT', 'INT', 'INTEGER', 'BIGINT', 'DECIMAL', 'NUMERIC', 'FLOAT', 'DOUBLE', 'REAL'];
const DATETIME = ['TIMESTAMP', 'DATETIME'];
const PG_INT_TYPES = ['SMALLINT', 'INTEGER', 'BIGINT'];
const PG_LEN_TYPES = ['CHARACTER VARYING', 'CHARACTER', 'NUMERIC'];
const PG_LEN_DEFAULT = { 'CHARACTER VARYING': '255', CHARACTER: '10', NUMERIC: '12,2' };
const PG_LEN_HINT = { 'CHARACTER VARYING': '255', CHARACTER: '10', NUMERIC: '12,2', TIMESTAMP: '0–6', 'TIMESTAMP WITH TIME ZONE': '0–6', TIME: '0–6' };
const getPgTypeGroups = () => [
  [L('Angka', 'Numeric'), ['SMALLINT', 'INTEGER', 'BIGINT', 'NUMERIC', 'REAL', 'DOUBLE PRECISION', 'MONEY']],
  [L('Teks', 'Text / String'), ['CHARACTER VARYING', 'CHARACTER', 'TEXT', 'UUID', 'JSON', 'JSONB', 'XML']],
  [L('Logika', 'Boolean'), ['BOOLEAN']],
  [L('Tanggal & waktu', 'Date & Time'), ['DATE', 'TIME', 'TIME WITH TIME ZONE', 'TIMESTAMP', 'TIMESTAMP WITH TIME ZONE', 'INTERVAL']],
  [L('Biner', 'Binary'), ['BYTEA']],
  [L('Jaringan', 'Network'), ['INET', 'CIDR', 'MACADDR']],
];
const getTypeGroups = () => dsPg() ? getPgTypeGroups() : [
  [L('Angka', 'Numeric'), ['INT', 'BIGINT', 'TINYINT', 'SMALLINT', 'MEDIUMINT', 'DECIMAL', 'FLOAT', 'DOUBLE', 'BIT', 'BOOLEAN']],
  [L('Teks', 'Text / String'), ['VARCHAR', 'CHAR', 'TEXT', 'TINYTEXT', 'MEDIUMTEXT', 'LONGTEXT', 'ENUM', 'SET', 'JSON', 'UUID']],
  [L('Tanggal & waktu', 'Date & Time'), ['DATE', 'DATETIME', 'TIMESTAMP', 'TIME', 'YEAR']],
  [L('Biner', 'Binary'), ['BLOB', 'TINYBLOB', 'MEDIUMBLOB', 'LONGBLOB', 'BINARY', 'VARBINARY']],
  [L('Lainnya', 'Other'), ['INTEGER', 'NUMERIC', 'REAL', 'BOOL', 'SERIAL', 'INET4', 'INET6', 'GEOMETRY', 'POINT', 'LINESTRING', 'POLYGON', 'MULTIPOINT', 'MULTILINESTRING', 'MULTIPOLYGON', 'GEOMETRYCOLLECTION']],
];
const LEN_DEFAULT = { VARCHAR: '255', CHAR: '10', VARBINARY: '255', BINARY: '16', DECIMAL: '12,2', NUMERIC: '12,2', ENUM: "'a','b'", SET: "'a','b'" };
const LEN_HINT = { VARCHAR: '255', CHAR: '10', DECIMAL: '12,2', ENUM: "'a','b'", SET: "'a','b'", DATETIME: '0–6', TIMESTAMP: '0–6', TIME: '0–6' };

const newCol = (o = {}) => ({ name: '', original: null, data_type: dsPg() ? 'CHARACTER VARYING' : 'VARCHAR', length: '255', unsigned: false, zerofill: false, nullable: true, default_kind: 'null', default_value: '', auto_increment: false, on_update: '', collation: '', comment: '', generated: '', ...o });
const isDirty = () => ds.obj ? (!ds.obj.ro && ds.obj.sql !== ds.obj.base) : (!!ds.design && (ds.base === null || JSON.stringify(ds.design) !== ds.base));
const dsDataPending = () => Object.values(ds.dataGrid.edits).reduce((n, r) => n + Object.keys(r).length, 0) + ds.dataGrid.del.size + ds.dataGrid.added.length;
const dsDataRowsChanged = () => new Set([...Object.keys(ds.dataGrid.edits).filter((r) => Object.keys(ds.dataGrid.edits[r]).length), ...ds.dataGrid.del]).size + ds.dataGrid.added.length;

async function dsConfirmDiscardDataEdits() {
  if (!dsDataPending()) return true;
  const ok = await dialog({
    title: L('Buang perubahan data?', 'Discard grid edits?'),
    body: `<p>${esc(L(`Ada ${dsDataRowsChanged()} baris yang diubah di tab Data dan belum disimpan.`, `${dsDataRowsChanged()} edited row(s) in the Data grid have not been saved.`))}</p>`,
    yes: L('Buang perubahan', 'Discard'), no: L('Tetap di sini', 'Go back'), danger: true,
  });
  if (ok) { ds.dataGrid.edits = {}; ds.dataGrid.del = new Set(); ds.dataGrid.added = []; }
  return ok;
}

async function dsConfirmCloseDataTx() {
  if (!ds.dataTx.active) return true;
  const ok = await dialog({
    title: L('Rollback transaksi Data yang terbuka?', 'Rollback open Data transaction?'),
    body: `<p>${L(`Masih ada transaksi terbuka untuk tabel <b>${esc(ds.dataTx.table)}</b>. Bila dilanjutkan, semua perubahan yang belum di-<b>Commit</b> akan dibatalkan (<b>ROLLBACK</b>).`, `There is an open transaction on table <b>${esc(ds.dataTx.table)}</b>. Continuing will roll back all uncommitted changes.`)}</p>`,
    yes: L('Rollback & Lanjutkan', 'Rollback & Continue'), no: L('Tetap di sini', 'Stay here'), danger: true,
  });
  if (!ok) return false;
  try { await dsDataTxFinish(false); }
  catch (err) { fail(L('Rollback gagal: ', 'Rollback failed: ') + err); return false; }
  return true;
}

async function dsConfirmDiscard() {
  if (isDirty()) {
    const ok = await dialog({
      title: L('Buang perubahan?', 'Discard changes?'),
      body: `<p>${L(`Perubahan pada <b>${esc(ds.obj ? (ds.obj.original || 'objek baru') : ds.design.name)}</b> belum disimpan.`, `Unsaved changes to <b>${esc(ds.obj ? (ds.obj.original || 'new object') : ds.design.name)}</b> will be lost.`)}</p>`,
      yes: L('Buang perubahan', 'Discard'), no: L('Tetap di sini', 'Stay here'), danger: true,
    });
    if (!ok) return false;
  }
  if (!(await dsConfirmDiscardDataEdits())) return false;
  if (!(await dsConfirmCloseDataTx())) return false;
  return true;
}

async function dsEnter() {
  const sel = $('ds-conn');
  if (!sel.value && conns.length === 1) { sel.value = conns[0].id; syncCombo(sel); }
  if (sel.value && sel.value !== ds.conn) await dsConnChanged();
  else if (!sel.value) $('ds-dbs').innerHTML = `<div class="empty">${conns.length ? esc(L('Pilih koneksi di atas.', 'Select a connection above.')) : L('Belum ada koneksi. <a data-view-link="conn">Tambah →</a>', 'No connections yet. <a data-view-link="conn">Add →</a>')}</div>`;
}

$('ds-conn').addEventListener('change', async () => {
  if (!(await dsConfirmDiscard())) { $('ds-conn').value = ds.conn; syncCombo($('ds-conn')); return; }
  dsConnChanged().catch(fail);
});

onConnRefresh(async (connId, dbName) => {
  if (ds.conn !== connId) return;
  dsRenderDbs();
  if (!ds.db || (dbName && dbName !== ds.db)) return;
  if (!(cache.dbs[connId] || []).includes(ds.db)) {
    toast(L(`Database ${ds.db} sudah tidak ada di server.`, `Database ${ds.db} no longer exists on the server.`), 'err');
    await dsConnChanged();
    return;
  }
  await dsSelectDb(ds.db, true);   // database sama: editor yang terbuka tidak ditutup
});
$('ds-refresh').onclick = (e) => busy(e.currentTarget, () => refreshConn(ds.conn));
$('ds-refresh-db').onclick = (e) => busy(e.currentTarget, () => refreshConn(ds.conn, { dbName: ds.db }));

/** Akhiri transaksi tab Data di backend lalu reset status UI. `commit=false` = ROLLBACK.
 *  Bila sesi sudah hilang di server (koneksi putus → server otomatis ROLLBACK), status UI tetap dibersihkan
 *  supaya pengguna tidak terjebak di mode transaksi. */
async function dsDataTxFinish(commit) {
  let warn = null, lost = false;
  try { warn = await api('query_finish', { session: ds.dataTx.session, commit }); }
  catch (err) {
    if (!/Tidak ada sesi aktif/i.test(String(err))) throw err;
    lost = true;
  }
  ds.dataTx = { active: false, session: ds.dataTx.session, conn: '', db: '', table: '', applied: 0 };
  ds.dataGrid = dsNewDataGrid(false);
  return { warn, lost };
}

/** DDL (ALTER/DROP) pada tabel/database yang sedang dipegang transaksi tab Data akan menunggu lock tanpa batas.
 *  Minta pengguna menyelesaikan transaksi itu dulu. */
async function dsEnsureNoDataTx(dbName) {
  if (!ds.dataTx.active || ds.dataTx.conn !== ds.conn || (dbName && ds.dataTx.db !== dbName)) return true;
  return dsConfirmCloseDataTx();
}

async function dsConnChanged() {
  // Dipanggil juga tanpa konfirmasi (mis. database hilang dari server): jangan tinggalkan transaksi menggantung.
  if (ds.dataTx.active) await dsDataTxFinish(false).catch(() => {});
  ds.conn = $('ds-conn').value;
  ds.db = ''; ds.table = null; ds.design = null; ds.roTable = null; ds.base = null; ds.refCols = {}; ds.obj = null;
  ds.dataSortCol = ''; ds.dataSortDir = ''; ds.dataFilterCol = ''; ds.dataFilterOp = 'contains'; ds.dataFilterVal = '';
  ds.dataGrid = dsNewDataGrid(false); ds.dataPage = null; ds.dataCtx = null;
  ds.dataTx = { active: false, session: 'ds-data', conn: '', db: '', table: '', applied: 0 };
  $('ds-tables').innerHTML = ''; $('ds-tables-head').hidden = true;
  const c = connById(ds.conn);
  const mysql = !c || hasDesigner(c);
  const routines = !c || isMysqlFamily(c) || isPgConn(c);
  const eng = connEngine(c);
  ds.tab = mysql ? 'cols' : 'data';
  if ($('ds-ns-title')) $('ds-ns-title').textContent = eng === 'postgres' ? tt('exp.schema', null, 'Schema') : tt('exp.db', null, 'Database');
  $('ds-new-db').hidden = !mysql;
  $$('#ds-kind [data-kind="FUNCTION"], #ds-kind [data-kind="PROCEDURE"]').forEach((b) => { b.hidden = !routines; });
  if (!routines && (ds.kind === 'FUNCTION' || ds.kind === 'PROCEDURE')) ds.kind = 'TABLE';
  dsDbPane(false);
  dsEmptyEditor();
  renderEnvIndicators();
  if (!ds.conn) return;
  $('ds-dbs').innerHTML = `<div class="empty">${esc(L('Memuat…', 'Loading…'))}</div>`;
  try {
    [ds.meta] = await Promise.all([ds.metaCache[ds.conn] || api('designer_meta', { connId: ds.conn }), getDbs(ds.conn, true)]);
    ds.metaCache[ds.conn] = ds.meta;
  } catch (e) { $('ds-dbs').innerHTML = `<div class="empty danger-text">${esc(e)}</div>`; throw e; }
  dsRenderDbs();
  const dbs = cache.dbs[ds.conn] || [];
  if (c?.default_db && dbs.includes(c.default_db)) dsSelectDb(c.default_db).catch(fail);
  else if (eng === 'sqlite' && dbs.length) dsSelectDb(dbs[0]).catch(fail);
  else if (eng === 'postgres' && dbs.includes('public')) dsSelectDb('public').catch(fail);
}

function dsRenderDbs() {
  const qv = $('ds-db-filter').value.toLowerCase();
  const dbs = (cache.dbs[ds.conn] || []).filter((d) => !qv || d.toLowerCase().includes(qv));
  const mysql = hasDesigner(connById(ds.conn));
  $('ds-dbs').innerHTML = dbs.length ? dbs.map((d) => `
    <div class="item ${d === ds.db ? 'active' : ''}" data-db="${esc(d)}">
      <span>🗄</span><div class="grow"><div class="t">${esc(d)}</div></div>
      ${mysql ? `<button class="btn icon ghost act" data-drop-db="${esc(d)}" title="${esc(L('Hapus database', 'Drop database'))}">🗑</button>` : ''}
    </div>`).join('') : `<div class="empty">${esc(L('Tidak ada database.', 'No databases.'))}</div>`;
}
$('ds-db-filter').addEventListener('input', dsRenderDbs);
$('ds-db-filter').addEventListener('keydown', (e) => {
  if (e.key === 'Escape' && ds.db) { e.preventDefault(); e.stopPropagation(); dsDbPane(false); }
  else if (e.key === 'Enter') { const it = $('ds-dbs').querySelector('[data-db]'); if (it) { e.preventDefault(); dsSelectDb(it.dataset.db).catch(fail); } }
});

/* Setelah database dipilih, daftar database diciutkan jadi satu baris pemilih agar daftar tabel
   mendapat hampir seluruh tinggi explorer. Klik baris itu (atau ⌘⇧D) untuk membukanya lagi. */
function dsDbPane(open) {
  ds.dbOpen = !ds.db || open;
  const cur = $('ds-db-current');
  cur.hidden = !ds.db;
  cur.dataset.db = ds.db || '';
  cur.setAttribute('aria-expanded', String(ds.dbOpen));
  $('ds-db-current-name').textContent = ds.db || '';
  $('ds-db-pane').hidden = !ds.dbOpen;
  if (ds.dbOpen && ds.db && open) setTimeout(() => { const f = $('ds-db-filter'); f.focus(); f.select(); }, 0);
  else if (!ds.dbOpen && $('ds-db-filter').value) { $('ds-db-filter').value = ''; dsRenderDbs(); }
}
$('ds-db-current').addEventListener('click', () => dsDbPane(!ds.dbOpen));
/* ⌘⇧D: tampilkan explorer bila tersembunyi, lalu buka pemilih database dengan fokus di kotak cari. */
function dsDbSwitch() {
  const app = document.querySelector('.app');
  if (explorerNarrow.matches ? !app.classList.contains('explorer-open') : app.classList.contains('no-explorer')) explorerToggle();
  dsDbPane(true);
}
$('ds-dbs').addEventListener('click', (e) => {
  const drop = e.target.closest('[data-drop-db]');
  if (drop) { e.stopPropagation(); dsDropDb(drop.dataset.dropDb).catch(fail); return; }
  const it = e.target.closest('[data-db]');
  if (it) dsSelectDb(it.dataset.db).catch(fail);
});

async function dsSelectDb(dbName, force = false) {
  if (dbName !== ds.db && !(await dsConfirmDiscard())) return;
  if (dbName !== ds.db) {
    ds.design = null; ds.roTable = null; ds.base = null; ds.table = null; ds.obj = null;
    ds.dataSortCol = ''; ds.dataSortDir = ''; ds.dataFilterCol = ''; ds.dataFilterOp = 'contains'; ds.dataFilterVal = '';
    ds.dataGrid = dsNewDataGrid(false); ds.dataPage = null; ds.dataCtx = null;
    dsEmptyEditor();
  }
  ds.db = dbName;
  ds.refCols = {};
  dsRenderDbs();
  dsDbPane(false);
  $('ds-tables-head').hidden = false;
  $('ds-tables').innerHTML = `<div class="empty">${esc(L('Memuat…', 'Loading…'))}</div>`;
  await Promise.all([getTables(ds.conn, dbName, force), getObjs(ds.conn, dbName, force)]);
  dsRenderTables();
}

function dsRenderTables() {
  dsKindCounts();
  const mysql = hasDesigner(connById(ds.conn));
  $('ds-new-table').hidden = !mysql;
  if (ds.kind !== 'TABLE') return dsRenderObjects();
  const qv = $('ds-table-filter').value.toLowerCase();
  const all = (cache.tables[ds.conn + '|' + ds.db] || []).filter((t) => !qv || t.name.toLowerCase().includes(qv));
  const base = all.filter((t) => t.table_type === 'BASE TABLE'), views = all.filter((t) => t.table_type !== 'BASE TABLE');
  $('ds-tables').innerHTML = (base.length ? base.map((t) => `
    <div class="item ${t.name === ds.table ? 'active' : ''}" data-table="${esc(t.name)}" title="${esc(t.engine)} · ~${fmt(t.rows_estimate)} ${esc(L('baris', 'rows'))} · ${bytes(t.size_bytes)}">
      <span>▦</span><div class="grow"><div class="t">${esc(t.name)}</div></div><span class="hint">${fmt(t.rows_estimate)}</span>
    </div>`).join('') : `<div class="empty">${esc(L('Belum ada tabel.', 'No tables yet.'))}${mysql ? L('<br>Klik <b>+ Tabel</b>.', '<br>Click <b>+ Table</b>.') : ''}</div>`) +
    (views.length ? `<div class="hint pad">${views.length} ${L('view — lihat tab', 'view(s) — see')} <a data-ds-kind="VIEW">View</a>.</div>` : '');
}
$('ds-table-filter').addEventListener('input', dsRenderTables);
$('ds-tables').addEventListener('click', (e) => {
  const k = e.target.closest('[data-ds-kind]');
  if (k) { dsSetKind(k.dataset.dsKind); return; }
  const it = e.target.closest('[data-table]');
  if (it) dsOpenTable(it.dataset.table).catch(fail);
  const ob = e.target.closest('[data-obj]');
  if (ob) dsOpenObject(ob.dataset.kind, ob.dataset.obj).catch(fail);
});

/* Explorer ada di semua halaman: buka halaman Designer dulu sebelum menampilkan tabel/objek. */
async function dsShow() {
  if (currentView !== 'designer') await go('designer');
  document.querySelector('.app').classList.remove('explorer-open');
  explorerSync();
  return currentView === 'designer';
}

async function dsOpenTable(name, opts = {}) {
  if (!(await dsShow())) return;
  const c = connById(ds.conn);
  if (!hasDesigner(c)) {
    if (name === ds.table && ds.roTable && !ds.obj && !opts.keepFilter) return;
    if (name !== ds.table && !(await dsConfirmDiscard())) return;
    if (name === ds.table && opts.keepFilter && !(await dsConfirmDiscardDataEdits())) return;
    $('ds-editor').innerHTML = `<div class="card muted">${esc(L('Memuat struktur tabel…', 'Loading table schema…'))}</div>`;
    const cols = await api('list_columns', { connId: ds.conn, dbName: ds.db, table: name });
    ds.obj = null; ds.design = null; ds.base = null;
    ds.table = name;
    ds.roTable = { name, cols };
    ds.dataOffset = 0;
    ds.dataGrid = dsNewDataGrid(ds.dataTx.active && ds.dataTx.conn === ds.conn && ds.dataTx.db === ds.db && ds.dataTx.table === name);
    ds.dataPage = null;
    if (!opts.keepFilter) {
      ds.dataSortCol = ''; ds.dataSortDir = ''; ds.dataFilterCol = ''; ds.dataFilterOp = 'contains'; ds.dataFilterVal = '';
    }
    if (!['data', 'cols', 'ddl'].includes(ds.tab)) ds.tab = 'data';
    dsRenderTables();
    dsRenderRoTable();
    return;
  }
  if (name === ds.table && ds.design && !ds.obj && !opts.keepFilter) return;
  if (name !== ds.table && !(await dsConfirmDiscard())) return;
  if (name === ds.table && opts.keepFilter && !(await dsConfirmDiscardDataEdits())) return;
  $('ds-editor').innerHTML = `<div class="card muted">${esc(L('Memuat struktur tabel…', 'Loading table schema…'))}</div>`;
  const design = await api('designer_load', { connId: ds.conn, dbName: ds.db, table: name });
  ds.obj = null; ds.roTable = null;
  ds.table = name; ds.design = design; ds.base = JSON.stringify(design); ds.dataOffset = 0;
  ds.dataGrid = dsNewDataGrid(ds.dataTx.active && ds.dataTx.conn === ds.conn && ds.dataTx.db === ds.db && ds.dataTx.table === name);
  ds.dataPage = null;
  if (!opts.keepFilter) {
    ds.dataSortCol = ''; ds.dataSortDir = ''; ds.dataFilterCol = ''; ds.dataFilterOp = 'contains'; ds.dataFilterVal = '';
  }
  if (ds.tab === 'ddl' || ds.tab === 'data') { /* tetap */ } else ds.tab = 'cols';
  dsRenderTables();
  dsRender();
}

async function dsRenderRoTable() {
  const t = ds.roTable;
  if (!t) return dsEmptyEditor();
  const c = connById(ds.conn);
  $('ds-editor').innerHTML = `
    <div class="card">
      <div class="ds-toolbar">
        <b class="mono">${esc(t.name)}</b>
        ${engineBadge(c)}
        <span class="badge" title="${esc(L('Edit struktur tabel via DB Designer mendukung MariaDB, MySQL, dan PostgreSQL; untuk koneksi ini gunakan SQL Query untuk edit data baris', 'Schema editing in DB Designer supports MariaDB, MySQL, and PostgreSQL; for this connection edit rows via SQL Query'))}">${esc(L('STRUKTUR HANYA BACA', 'READ-ONLY SCHEMA'))}</span>
        <span class="spacer"></span>
        <button class="btn ghost" id="ds-query" title="${esc(L('Buka SELECT tabel ini di SQL Query (bisa edit grid langsung)', 'Open SELECT in SQL Query (live grid editing supported)'))}">${esc(L('⌨ Buka di SQL Query', '⌨ Open in SQL Query'))}</button>
      </div>
      <div class="tabs">
        ${[['data', 'Data'], ['cols', L('Kolom', 'Columns'), t.cols.length], ['ddl', 'DDL']]
          .map(([k, l, n]) => `<button class="tab ${ds.tab === k ? 'active' : ''}" data-tab="${k}">${l}${n != null ? `<span class="cnt">${n}</span>` : ''}</button>`).join('')}
      </div>
      <div id="ds-tab"></div>
    </div>`;
  $('ds-query').onclick = () => qOpenWith(ds.conn, ds.db, `SELECT *\nFROM ${qidFor(t.name, ds.conn)}\nLIMIT 100;`).catch(fail);
  $$('.tab', $('ds-editor')).forEach((b) => b.onclick = async () => {
    if (b.dataset.tab === ds.tab) return;
    if (ds.tab === 'data' && !(await dsConfirmDiscardDataEdits())) return;
    ds.tab = b.dataset.tab;
    dsRenderRoTable();
  });
  if (ds.tab === 'cols') {
    $('ds-tab').innerHTML = `<div class="table-wrap"><table>
      <thead><tr><th>#</th><th>${esc(L('Kolom', 'Column'))}</th><th>${esc(L('Tipe', 'Type'))}</th><th>Null</th><th>${esc(L('Kunci', 'Key'))}</th><th>Default</th><th>${esc(L('Keterangan', 'Extra'))}</th></tr></thead>
      <tbody>${t.cols.map((col, idx) => `<tr>
        <td class="rn">${idx + 1}</td>
        <td class="mono"><b>${esc(col.name)}</b></td>
        <td class="mono">${esc(col.col_type)}</td>
        <td>${col.nullable ? '<span class="muted">YES</span>' : '<span class="badge">NOT NULL</span>'}</td>
        <td>${col.key === 'PRI' ? '<span class="badge acc">PK</span>' : esc(col.key || '')}</td>
        <td class="mono">${col.default == null ? '<span class="null">NULL</span>' : esc(col.default)}</td>
        <td class="small muted">${esc(col.extra || '')}</td>
      </tr>`).join('')}</tbody>
    </table></div>`;
  } else if (ds.tab === 'ddl') {
    $('ds-tab').innerHTML = `<div class="muted">${esc(L('Memuat…', 'Loading…'))}</div>`;
    try {
      const sql = await api('show_create', { connId: ds.conn, dbName: ds.db, table: t.name });
      if (ds.tab === 'ddl' && ds.roTable === t) {
        $('ds-tab').innerHTML = `<div class="pre-wrap"><pre id="ds-ddl">${esc(sql)}</pre><button class="btn small copy" id="ds-copy">${esc(tt('common.copy', null, 'Salin'))}</button></div>`;
        $('ds-copy')?.addEventListener('click', () => copyText($('ds-ddl').textContent, L('SQL disalin.', 'SQL copied.')));
      }
    } catch (e) { $('ds-tab').innerHTML = `<div class="callout err">${esc(e)}</div>`; }
  } else {
    dataView('ds-tab', t.name, () => ds.roTable === t && ds.tab === 'data', () => dsRenderRoTable());
  }
}

function dsEmptyEditor() {
  const mysql = !ds.conn || hasDesigner(connById(ds.conn));
  $('ds-editor').innerHTML = `<div class="card empty-state"><div class="big-ico">▦</div>
    <h2>${esc(ds.db ? (mysql ? L('Pilih tabel di kiri, atau buat tabel baru', 'Select a table on the left, or create a new table') : L('Pilih tabel atau view di kiri', 'Select a table or view on the left')) : L('Pilih database/schema di kiri', 'Select a database/schema on the left'))}</h2>
    <p class="muted">${ds.db ? (mysql ? L('Klik <b>+ Tabel</b> untuk membuat tabel baru.', 'Click <b>+ Table</b> to create a new table.') : esc(L('Klik nama tabel untuk melihat data, kolom, dan DDL.', 'Click a table to inspect data, columns, and DDL.'))) : (mysql ? L('Atau klik <b>+ Database</b> untuk membuat database baru.', 'Or click <b>+ Database</b> to create a new database.') : '')}</p></div>`;
}

$('ds-new-table').onclick = async () => {
  if (!(await dsShow())) return;
  if (ds.kind !== 'TABLE') return dsNewObject(ds.kind).catch(fail);
  if (!(await dsConfirmDiscard())) return;
  ds.obj = null;
  const engine = dsPg() ? 'PostgreSQL' : (ds.meta?.engines.find(([, d]) => d)?.[0] || 'InnoDB');
  ds.table = null;
  ds.design = {
    name: 'tabel_baru', original: null, engine: engine === 'InnoDB' ? 'InnoDB' : engine, collation: '', comment: '',
    columns: [newCol({ name: 'id', data_type: 'BIGINT', length: '', unsigned: !dsPg(), nullable: false, default_kind: 'none', auto_increment: true })],
    indexes: [{ name: 'PRIMARY', original: null, kind: 'PRIMARY', columns: ['id'] }],
    fks: [],
  };
  ds.base = null; ds.tab = 'cols';
  dsRenderTables();
  dsRender();
  setTimeout(() => { const n = $('ds-name'); n?.focus(); n?.select(); }, 30);
};

$('ds-new-db').onclick = async () => {
  if (!ds.conn) return fail(L('Pilih koneksi dulu.', 'Select a connection first.'));
  if (dsPg()) {
    const okPg = await dialog({
      title: L('Schema baru', 'New schema'),
      body: `<label>${esc(L('Nama schema', 'Schema name'))}<input id="nd-name" placeholder="${esc(L('mis. hr', 'e.g. hr'))}" autocomplete="off"></label>`,
      yes: L('Buat Schema', 'Create Schema'),
    });
    if (!okPg) return;
    const schema = $('nd-name').value.trim();
    if (!schema) return fail(L('Nama schema wajib diisi.', 'Schema name is required.'));
    try {
      await api('create_database', { connId: ds.conn, name: schema, collation: '' });
      toast(L(`Schema ${schema} dibuat.`, `Schema ${schema} created.`), 'ok');
      delete cache.dbs[ds.conn];
      await getDbs(ds.conn, true);
      dsRenderDbs();
      await dsSelectDb(schema, true);
    } catch (e) { fail(e); }
    return;
  }
  const colls = ds.meta?.collations || [];
  const pref = ['utf8mb4_unicode_ci', 'utf8mb4_general_ci'].find((c) => colls.some(([n]) => n === c)) || '';
  const ok = await dialog({
    title: L('Database baru', 'New database'),
    body: `<label>${esc(L('Nama database', 'Database name'))}<input id="nd-name" placeholder="${esc(tt('conn.default_db_ph', null, 'mis. my_database'))}" autocomplete="off"></label>
      <label>Collation <span class="hint">${esc(L('(utf8mb4_unicode_ci disarankan untuk Laravel)', '(utf8mb4_unicode_ci recommended for Laravel)'))}</span>
        <select id="nd-coll" class="combo"><option value="">${esc(L('(default server)', '(server default)'))}</option>${colls.map(([n, cs]) => `<option value="${esc(n)}" ${n === pref ? 'selected' : ''}>${esc(n)} — ${esc(cs)}</option>`).join('')}</select></label>`,
    yes: L('Buat Database', 'Create Database'),
    onOpen: () => enhanceCombo($('nd-coll')),
  });
  if (!ok) return;
  const name = $('nd-name').value.trim();
  if (!name) return fail(L('Nama database wajib diisi.', 'Database name is required.'));
  try {
    await api('create_database', { connId: ds.conn, name, collation: $('nd-coll').value });
    toast(L(`Database ${name} dibuat.`, `Database ${name} created.`), 'ok');
    await getDbs(ds.conn, true);
    delete cache.dbs[ds.conn];
    await getDbs(ds.conn, true);
    dsRenderDbs();
    await dsSelectDb(name, true);
  } catch (e) { fail(e); }
};

async function dsDropDb(name) {
  if (!(await dsEnsureNoDataTx(name))) return;
  const tables = await getTables(ds.conn, name).catch(() => []);
  const ok = await dialog({
    title: dsPg() ? L(`Hapus schema ${name}?`, `Drop schema ${name}?`) : L(`Hapus database ${name}?`, `Drop database ${name}?`),
    body: `<div class="callout err">${L(`⚠ Database <b>${esc(name)}</b> beserta <b>${fmt(tables.length)} tabel/view dan SELURUH datanya</b> akan dihapus permanen. Tidak bisa dibatalkan.`, `⚠ Database <b>${esc(name)}</b> along with <b>${fmt(tables.length)} tables/views and ALL its data</b> will be permanently deleted. This cannot be undone.`)}</div>`,
    typeWord: name, yes: L('Hapus Database', 'Drop Database'), danger: true,
  });
  if (!ok) return;
  await api('drop_database', { connId: ds.conn, name, confirm: name });
  toast(L(`Database ${name} dihapus.`, `Database ${name} dropped.`), 'ok');
  if (ds.db === name) { ds.db = ''; ds.table = null; ds.design = null; ds.base = null; ds.obj = null; $('ds-tables').innerHTML = ''; $('ds-tables-head').hidden = true; dsDbPane(false); dsEmptyEditor(); }
  dropTableCache(ds.conn, name);
  await getDbs(ds.conn, true);
  dsRenderDbs();
}

/* ---------- Render editor ---------- */
function dsRender() {
  const d = ds.design;
  if (!d) return dsEmptyEditor();
  const isNew = !d.original;
  const nIdx = d.indexes.length, nFk = d.fks.length;
  $('ds-editor').innerHTML = `
    <div class="card">
      <div class="ds-toolbar">
        <input class="name" id="ds-name" value="${esc(d.name)}" title="${esc(L('Nama tabel', 'Table name'))}">
        ${isNew ? `<span class="badge ok">${esc(L('BARU', 'NEW'))}</span>` : `<span class="badge">${esc(d.engine)}</span>`}
        <span class="dirty-dot" id="ds-dirty"></span>
        <span class="spacer"></span>
        <button class="btn" id="ds-revert" title="${esc(L('Kembalikan ke struktur di server', 'Revert to server schema'))}">${esc(L('↺ Batalkan perubahan', '↺ Discard changes'))}</button>
        ${isNew ? '' : `<button class="btn ghost" id="ds-query" title="${esc(L('Buka SELECT tabel ini di SQL Query', 'Open SELECT in SQL Query'))}">⌨ Query</button><button class="btn danger ghost" id="ds-drop">${esc(L('Hapus tabel', 'Drop table'))}</button>`}
        <button class="btn primary" id="ds-save">${esc(tt('common.save', null, 'Simpan'))} <kbd>${esc(K('⌘S'))}</kbd></button>
      </div>
      <div class="tabs">
        ${[['cols', L('Kolom', 'Columns'), d.columns.length], ['idx', L('Index', 'Indexes'), nIdx], ['fk', 'Foreign Key', nFk], ['opt', L('Opsi', 'Options')], ['ddl', 'DDL'], ['data', 'Data']]
          .map(([k, l, n]) => `<button class="tab ${ds.tab === k ? 'active' : ''}" data-tab="${k}" ${isNew && k === 'data' ? 'disabled' : ''}>${l}${n != null ? `<span class="cnt">${n}</span>` : ''}</button>`).join('')}
      </div>
      <div id="ds-tab"></div>
    </div>`;
  $('ds-name').addEventListener('input', (e) => { d.name = e.target.value; dsDirty(); });
  $('ds-revert').onclick = async () => {
    if (!isDirty()) return toast(L('Tidak ada perubahan.', 'No changes.'));
    if (!(await dialog({ title: L('Batalkan semua perubahan?', 'Discard all changes?'), body: `<p>${esc(L('Desain dikembalikan seperti di server (atau draf dihapus bila tabel baru).', 'Design reverts to server state (or draft discarded for new table).'))}</p>`, yes: L('Batalkan perubahan', 'Discard changes'), danger: true }))) return;
    if (isNew) { ds.design = null; ds.base = null; dsEmptyEditor(); return; }
    ds.design = JSON.parse(ds.base); dsRender();
  };
  $('ds-save').onclick = () => dsSave();
  if (!isNew) {
    $('ds-drop').onclick = () => dsDropTable().catch(fail);
    $('ds-query').onclick = () => qOpenWith(ds.conn, ds.db, `SELECT *\nFROM ${qidFor(d.original, ds.conn)}\nLIMIT 100;`).catch(fail);
  }
  $$('.tab', $('ds-editor')).forEach((b) => b.onclick = async () => {
    if (b.disabled || b.dataset.tab === ds.tab) return;
    if (ds.tab === 'data' && !(await dsConfirmDiscardDataEdits())) return;
    ds.tab = b.dataset.tab;
    dsRender();
  });
  dsDirty();
  ({ cols: dsRenderCols, idx: dsRenderIdx, fk: dsRenderFk, opt: dsRenderOpt, ddl: dsRenderDdl, data: dsRenderData })[ds.tab]();
}

function dsDirty() {
  const el = $('ds-dirty');
  if (!el) return;
  const cur = ds.obj || ds.design;
  el.textContent = cur && isDirty() ? (cur.original ? L('● belum disimpan', '● unsaved') : L('● draf belum dibuat', '● new draft')) : '';
}

/* ---------- Tab Kolom ---------- */
function typeOptions(cur) {
  const groups = getTypeGroups();
  const known = new Set(groups.flatMap(([, t]) => t));
  const extra = cur && !known.has(cur) ? `<option selected>${esc(cur)}</option>` : '';
  return extra + groups.map(([g, ts]) => `<optgroup label="${esc(g)}">${ts.map((t) => `<option ${t === cur ? 'selected' : ''}>${t}</option>`).join('')}</optgroup>`).join('');
}
const pkCols = () => ds.design.indexes.find((i) => i.kind === 'PRIMARY')?.columns.map((c) => c.replace(/\(\d+\)$/, '')) || [];
function baseCol(c) {
  if (!ds.base || !c.original) return null;
  return JSON.parse(ds.base).columns.find((x) => x.name === c.original) || null;
}

function dsRenderCols() {
  const d = ds.design;
  const pk = pkCols();
  const pgm = dsPg();
  $('ds-tab').innerHTML = `
    <div class="actions tight" style="margin-bottom:10px">
      <button class="btn small primary" id="ds-add-col">${esc(L('+ Kolom', '+ Column'))}</button>
      <button class="btn small" id="ds-add-ts" title="created_at & updated_at (TIMESTAMP NULL)">+ timestamps (Laravel)</button>
      <button class="btn small" id="ds-add-sd" title="deleted_at (TIMESTAMP NULL)">+ soft delete</button>
    </div>
    <div class="table-wrap">
    <table class="grid-edit">
      <thead><tr><th></th><th>${esc(L('Nama', 'Name'))}</th><th>${esc(L('Tipe', 'Type'))}</th><th>${esc(L('Panjang / Nilai', 'Length / Values'))}</th>${pgm ? '' : `<th title="${esc(L('Unsigned (angka tanpa minus)', 'Unsigned (non-negative integers)'))}">Unsigned</th>`}<th title="${esc(L('Boleh NULL (kosong)', 'Allow NULL'))}">Null</th><th>Default</th><th title="${pgm ? 'Identity (GENERATED BY DEFAULT AS IDENTITY)' : 'Auto increment'}">AI</th><th title="Primary key">PK</th><th>${esc(L('Komentar', 'Comment'))}</th><th></th></tr></thead>
      <tbody id="ds-cols">${d.columns.map((c, i) => {
        const b = baseCol(c);
        const cls = c.generated ? 'locked' : !c.original ? 'new' : b && JSON.stringify(b) !== JSON.stringify(c) ? 'changed' : '';
        const t = (c.data_type || '').toUpperCase();
        const dis = c.generated ? 'disabled' : '';
        return `<tr data-i="${i}" class="${cls}">
          <td>${pgm ? '' : `<div class="move"><button data-a="up" title="${esc(L('Naik', 'Move up'))}" ${dis}>▲</button><button data-a="down" title="${esc(L('Turun', 'Move down'))}" ${dis}>▼</button></div>`}</td>
          <td><input class="nm" data-f="name" value="${esc(c.name)}" placeholder="${esc(L('nama_kolom', 'column_name'))}" ${dis}>${c.generated ? '<div><span class="badge">GENERATED</span></div>' : ''}</td>
          <td><select data-f="data_type" ${dis}>${typeOptions(t)}</select></td>
          <td><input class="len" data-f="length" value="${esc(c.length)}" placeholder="${esc((pgm ? PG_LEN_HINT : LEN_HINT)[t] || '')}" ${dis}></td>
          ${pgm ? '' : `<td class="c"><input type="checkbox" data-f="unsigned" ${c.unsigned ? 'checked' : ''} ${NUMERIC.includes(t) ? dis : 'disabled'}></td>`}
          <td class="c"><input type="checkbox" data-f="nullable" ${c.nullable ? 'checked' : ''} ${pk.includes(c.name) ? `disabled title="${esc(L('Kolom primary key tidak boleh NULL', 'Primary key columns cannot be NULL'))}"` : dis}></td>
          <td><div class="def-cell">
            <select data-f="default_kind" ${dis}>
              <option value="none" ${c.default_kind === 'none' ? 'selected' : ''}>${esc(L('Tidak ada', 'None'))}</option>
              <option value="null" ${c.default_kind === 'null' ? 'selected' : ''} ${c.nullable ? '' : 'disabled'}>NULL</option>
              <option value="value" ${c.default_kind === 'value' ? 'selected' : ''}>${esc(L('Nilai', 'Value'))}</option>
              <option value="expr" ${c.default_kind === 'expr' ? 'selected' : ''}>${esc(L('Ekspresi', 'Expression'))}</option>
            </select>
            ${c.default_kind === 'value' || c.default_kind === 'expr' ? `<input data-f="default_value" value="${esc(c.default_value)}" placeholder="${c.default_kind === 'expr' ? (pgm ? 'now()' : 'CURRENT_TIMESTAMP') : esc(L('nilai', 'value'))}" ${dis}>` : ''}
            ${!pgm && DATETIME.includes(t) ? `<label class="check small" title="ON UPDATE CURRENT_TIMESTAMP"><input type="checkbox" data-f="on_update" ${c.on_update ? 'checked' : ''} ${dis}>on update</label>` : ''}
          </div></td>
          <td class="c"><input type="checkbox" data-f="auto_increment" ${c.auto_increment ? 'checked' : ''} ${(pgm ? PG_INT_TYPES.includes(t) : NUMERIC.includes(t) && !['DECIMAL', 'NUMERIC', 'FLOAT', 'DOUBLE', 'REAL'].includes(t)) ? dis : 'disabled'}></td>
          <td class="c"><input type="checkbox" data-f="pk" ${pk.includes(c.name) ? 'checked' : ''} ${dis}></td>
          <td><input data-f="comment" value="${esc(c.comment)}" placeholder="—" ${dis}></td>
          <td><button class="btn icon ghost danger" data-a="del" title="${esc(L('Hapus kolom', 'Delete column'))}">✕</button></td>
        </tr>`;
      }).join('')}</tbody>
    </table></div>
    <div class="legend"><span class="l-new">${esc(L('kolom baru', 'new column'))}</span><span class="l-chg">${esc(L('kolom diubah', 'modified column'))}</span><span>${L('Perubahan baru berlaku setelah <b>Simpan</b>.', 'Changes apply only after clicking <b>Save</b>.')}</span></div>`;
  $('ds-add-col').onclick = () => {
    const n = d.columns.length + 1;
    let name = `kolom_${n}`;
    while (d.columns.some((c) => c.name === name)) name += '_';
    d.columns.push(newCol({ name }));
    dsRender();
    setTimeout(() => { const ins = $$('#ds-cols input.nm'); ins[ins.length - 1]?.select(); }, 20);
  };
  $('ds-add-ts').onclick = () => {
    let added = 0;
    for (const nm of ['created_at', 'updated_at']) if (!d.columns.some((c) => c.name === nm)) { d.columns.push(newCol({ name: nm, data_type: 'TIMESTAMP', length: '' })); added++; }
    added ? dsRender() : toast(L('created_at & updated_at sudah ada.', 'created_at & updated_at already exist.'));
  };
  $('ds-add-sd').onclick = () => {
    if (d.columns.some((c) => c.name === 'deleted_at')) return toast(L('deleted_at sudah ada.', 'deleted_at already exists.'));
    d.columns.push(newCol({ name: 'deleted_at', data_type: 'TIMESTAMP', length: '' }));
    dsRender();
  };
  const body = $('ds-cols');
  body.addEventListener('input', (e) => {
    const f = e.target.dataset.f, i = e.target.closest('tr')?.dataset.i;
    if (i == null || !['length', 'default_value', 'comment'].includes(f)) return;
    d.columns[i][f] = e.target.value;
    dsDirty();
  });
  body.addEventListener('change', (e) => {
    const el = e.target, f = el.dataset.f, i = Number(el.closest('tr')?.dataset.i);
    if (!f || Number.isNaN(i)) return;
    const c = d.columns[i];
    if (f === 'name') { dsRenameCol(c.name, el.value.trim()); c.name = el.value.trim(); }
    else if (f === 'data_type') {
      c.data_type = el.value;
      const t = el.value;
      if (pgm) {
        c.length = PG_LEN_DEFAULT[t] ?? (PG_LEN_TYPES.includes(t) ? c.length : '');
        c.unsigned = false; c.zerofill = false; c.on_update = '';
        if (!PG_INT_TYPES.includes(t)) c.auto_increment = false;
      } else {
        c.length = LEN_DEFAULT[t] ?? (['ENUM', 'SET', 'VARCHAR', 'CHAR', 'DECIMAL'].includes(t) ? c.length : '');
        if (!NUMERIC.includes(t)) { c.unsigned = false; c.auto_increment = false; c.zerofill = false; }
        if (!DATETIME.includes(t)) c.on_update = '';
      }
    } else if (f === 'nullable') {
      c.nullable = el.checked;
      if (!c.nullable && c.default_kind === 'null') c.default_kind = 'none';
      if (c.nullable && c.default_kind === 'none' && !c.original) c.default_kind = 'null';
    } else if (f === 'default_kind') {
      c.default_kind = el.value;
      if (el.value === 'expr' && !c.default_value) c.default_value = 'CURRENT_TIMESTAMP';
    } else if (f === 'on_update') c.on_update = el.checked ? 'CURRENT_TIMESTAMP' : '';
    else if (f === 'unsigned') c.unsigned = el.checked;
    else if (f === 'auto_increment') {
      c.auto_increment = el.checked;
      if (el.checked) {
        if (!pgm) d.columns.forEach((x) => { if (x !== c) x.auto_increment = false; });
        c.nullable = false; c.default_kind = 'none';
        if (!pgm && !d.indexes.some((x) => x.columns[0]?.replace(/\(\d+\)$/, '') === c.name)) dsSetPk(c.name, true);
      }
    } else if (f === 'pk') { dsSetPk(c.name, el.checked); if (el.checked) { c.nullable = false; if (c.default_kind === 'null') c.default_kind = 'none'; } }
    else return;
    dsRender();
  });
  body.addEventListener('click', (e) => {
    const a = e.target.closest('[data-a]')?.dataset.a;
    if (!a) return;
    const i = Number(e.target.closest('tr').dataset.i);
    if (a === 'up' && i > 0) [d.columns[i - 1], d.columns[i]] = [d.columns[i], d.columns[i - 1]];
    else if (a === 'down' && i < d.columns.length - 1) [d.columns[i + 1], d.columns[i]] = [d.columns[i], d.columns[i + 1]];
    else if (a === 'del') {
      const c = d.columns[i];
      if (d.columns.length === 1) return toast(L('Tabel butuh minimal 1 kolom.', 'Table requires at least 1 column.'), 'err');
      d.columns.splice(i, 1);
      const before = d.indexes.length + d.fks.length;
      d.indexes.forEach((x) => { x.columns = x.columns.filter((n) => n.replace(/\(\d+\)$/, '') !== c.name); if (x.include) x.include = x.include.filter((n) => n !== c.name); });
      d.indexes = d.indexes.filter((x) => x.columns.length);
      d.fks = d.fks.filter((fk) => !fk.columns.includes(c.name));
      if (c.original) toast(L(`Kolom ${c.name} akan dihapus saat disimpan${before !== d.indexes.length + d.fks.length ? ' (index/FK terkait ikut dilepas)' : ''}.`, `Column ${c.name} will be dropped on save${before !== d.indexes.length + d.fks.length ? ' (related index/FK removed)' : ''}.`));
    } else return;
    dsRender();
  });
}

function dsRenameCol(from, to) {
  if (!from || from === to) return;
  const d = ds.design;
  d.indexes.forEach((i) => (i.columns = i.columns.map((c) => { const m = c.match(/^(.*?)(\(\d+\))?$/); return m[1] === from ? to + (m[2] || '') : c; })));
  d.fks.forEach((f) => (f.columns = f.columns.map((c) => (c === from ? to : c))));
}

function dsSetPk(col, on) {
  const d = ds.design;
  let pk = d.indexes.find((i) => i.kind === 'PRIMARY');
  if (on) {
    if (!pk) { pk = { name: 'PRIMARY', original: null, kind: 'PRIMARY', columns: [] }; d.indexes.unshift(pk); }
    if (!pk.columns.some((c) => c.replace(/\(\d+\)$/, '') === col)) pk.columns.push(col);
  } else if (pk) {
    pk.columns = pk.columns.filter((c) => c.replace(/\(\d+\)$/, '') !== col);
    if (!pk.columns.length) d.indexes = d.indexes.filter((i) => i !== pk);
  }
}

/* ---------- Tab Index ---------- */
function colChips(list, owner, key) {
  return `<div class="chips">${list.map((c, j) => `<span class="chip"><span class="ord">${j + 1}.</span>${esc(c)}<button data-rm="${key}" data-o="${owner}" data-j="${j}" title="${esc(tt('common.delete', null, 'Hapus'))}">✕</button></span>`).join('')}
    <select data-add="${key}" data-o="${owner}" style="max-width:150px"><option value="">${esc(L('+ kolom', '+ column'))}</option>${ds.design.columns.filter((c) => !list.some((x) => x.replace(/\(\d+\)$/, '') === c.name)).map((c) => `<option>${esc(c.name)}</option>`).join('')}</select></div>`;
}

function dsRenderIdx() {
  const d = ds.design;
  $('ds-tab').innerHTML = `
    <div class="actions tight" style="margin-bottom:10px"><button class="btn small primary" id="ds-add-idx">+ Index</button>
      ${dsPg() && d.original ? `<label class="check small" title="${esc(L('Jalankan CREATE/DROP INDEX CONCURRENTLY di luar transaksi agar tidak mengunci penulisan tabel besar', 'Run CREATE/DROP INDEX CONCURRENTLY outside a transaction to avoid blocking writes on large tables'))}"><input type="checkbox" id="ds-idx-conc" ${d.index_concurrently ? 'checked' : ''}> ${esc(L('Tanpa kunci tulis (CONCURRENTLY)', 'Non-blocking (CONCURRENTLY)'))}</label>` : ''}
      <span class="hint">${dsPg() ? L('Index mempercepat pencarian. UNIQUE menolak nilai kembar. Metode: btree, hash, GIN, GiST, SP-GiST, BRIN. Kolom bisa berupa ekspresi (mis. lower(nama)) atau memakai opclass/DESC (ketik di kotak lalu Enter). INCLUDE = kolom tambahan (covering), WHERE = index parsial, WITH = parameter (mis. fillfactor=70). Constraint EXCLUDE tidak ditampilkan.', 'Indexes speed up lookups. UNIQUE rejects duplicates. Method: btree, hash, GIN, GiST, SP-GiST, BRIN. A key can be an expression (e.g. lower(name)) or use an opclass/DESC (type it in the box and press Enter). INCLUDE = extra covering columns, WHERE = partial index, WITH = parameters (e.g. fillfactor=70). EXCLUDE constraints are not shown.') : L('Index mempercepat pencarian. UNIQUE menolak nilai kembar. Prefix panjang (mis. <code>nama(20)</code>) dipertahankan dari server.', 'Indexes speed up lookups. UNIQUE rejects duplicates. Prefix lengths (e.g. <code>name(20)</code>) from server are preserved.')}</span></div>
    <div class="table-wrap"><table class="grid-edit">
      <thead><tr><th>${esc(L('Nama', 'Name'))}</th><th>${esc(L('Jenis', 'Type'))}</th>${dsPg() ? `<th>${esc(L('Metode', 'Method'))}</th>` : ''}<th>${esc(L('Kolom (berurutan)', 'Columns (ordered)'))}</th>${dsPg() ? `<th>INCLUDE</th><th>WHERE</th><th>WITH</th>` : ''}<th></th></tr></thead>
      <tbody id="ds-idx">${d.indexes.map((x, i) => `<tr data-i="${i}" class="${x.original ? '' : 'new'}">
        <td><input class="nm" data-f="name" value="${esc(x.name)}" ${x.kind === 'PRIMARY' ? 'disabled' : ''}></td>
        <td><select data-f="kind">${(dsPg() ? ['PRIMARY', 'UNIQUE', 'INDEX'] : ['PRIMARY', 'UNIQUE', 'INDEX', 'FULLTEXT', 'SPATIAL']).map((k) => `<option ${k === x.kind ? 'selected' : ''} ${k === 'PRIMARY' && x.kind !== 'PRIMARY' && d.indexes.some((y) => y.kind === 'PRIMARY') ? 'disabled' : ''}>${k}</option>`).join('')}</select></td>
        ${dsPg() ? `<td><select data-f="method" ${x.kind === 'PRIMARY' || x.kind === 'UNIQUE' || x.constraint ? 'disabled' : ''}>${['btree', 'hash', 'gin', 'gist', 'spgist', 'brin'].concat(x.method && !['btree', 'hash', 'gin', 'gist', 'spgist', 'brin'].includes(x.method) ? [x.method] : []).map((m) => `<option ${m === (x.method || 'btree') ? 'selected' : ''}>${m}</option>`).join('')}</select></td>` : ''}
        <td>${colChips(x.columns, i, 'idx')}${dsPg() && x.kind !== 'PRIMARY' ? `<input class="mono" data-raw="idx" data-o="${i}" placeholder="${esc(L('ekspresi / opclass + Enter', 'expression / opclass + Enter'))}" style="width:170px;margin-left:4px">` : ''}</td>
        ${dsPg() ? `<td><input class="mono" data-f="include" value="${esc((x.include || []).join(', '))}" style="width:110px" ${x.kind === 'PRIMARY' || x.constraint ? 'disabled' : ''}></td><td><input class="mono" data-f="predicate" value="${esc(x.predicate || '')}" style="width:150px" ${x.kind === 'PRIMARY' || x.constraint ? 'disabled' : ''}></td><td><input class="mono" data-f="options" value="${esc(x.options || '')}" style="width:110px" ${x.kind === 'PRIMARY' || x.constraint ? 'disabled' : ''}></td>` : ''}
        <td><button class="btn icon ghost danger" data-del="${i}" title="${esc(L('Hapus index', 'Delete index'))}">✕</button></td>
      </tr>`).join('') || `<tr><td colspan="4" class="muted">${esc(L('Belum ada index.', 'No indexes yet.'))}</td></tr>`}</tbody>
    </table></div>`;
  enhanceNames($('ds-idx'), 'select[data-add]', 150);
  const concEl = $('ds-idx-conc');
  if (concEl) concEl.onchange = () => { d.index_concurrently = concEl.checked; };
  $('ds-add-idx').onclick = () => {
    let n = 1;
    while (d.indexes.some((x) => x.name === `idx_${d.name}_${n}`)) n++;
    d.indexes.push({ name: `idx_${d.name}_${n}`, original: null, kind: 'INDEX', columns: [] });
    dsRender();
  };
  const tb = $('ds-idx');
  tb.addEventListener('change', (e) => {
    const el = e.target, row = el.closest('tr'), i = Number(row?.dataset.i);
    if (el.dataset.add === 'idx' && el.value) d.indexes[el.dataset.o].columns.push(el.value);
    else if (el.dataset.f === 'name') d.indexes[i].name = el.value.trim();
    else if (el.dataset.f === 'method') { d.indexes[i].method = el.value === 'btree' ? '' : el.value; if (el.value !== 'btree' && d.indexes[i].kind === 'UNIQUE') d.indexes[i].kind = 'INDEX'; }
    else if (el.dataset.f === 'include') d.indexes[i].include = el.value.split(',').map((v) => v.trim()).filter(Boolean);
    else if (el.dataset.f === 'predicate') d.indexes[i].predicate = el.value.trim();
    else if (el.dataset.f === 'options') d.indexes[i].options = el.value.trim();
    else if (el.dataset.f === 'kind') { d.indexes[i].kind = el.value; if (el.value === 'UNIQUE' || el.value === 'PRIMARY') d.indexes[i].method = ''; if (el.value === 'PRIMARY') d.indexes[i].name = 'PRIMARY'; else if (d.indexes[i].name === 'PRIMARY') d.indexes[i].name = `idx_${d.name}`; }
    else return;
    dsRender();
  });
  tb.addEventListener('keydown', (e) => {
    const el = e.target;
    if (el.dataset?.raw === 'idx' && e.key === 'Enter' && el.value.trim()) { e.preventDefault(); d.indexes[el.dataset.o].columns.push(el.value.trim()); dsRender(); }
  });
  tb.addEventListener('click', (e) => {
    const rm = e.target.closest('[data-rm]');
    if (rm) { d.indexes[rm.dataset.o].columns.splice(Number(rm.dataset.j), 1); dsRender(); return; }
    const del = e.target.closest('[data-del]');
    if (del) { d.indexes.splice(Number(del.dataset.del), 1); dsRender(); }
  });
}

/* ---------- Tab Foreign Key ---------- */
async function refColumns(table) {
  if (!table) return [];
  if (!ds.refCols[table]) {
    const [dbn, tn] = table.includes('.') ? table.split('.') : [ds.db, table];
    ds.refCols[table] = (await api('list_columns', { connId: ds.conn, dbName: dbn, table: tn })).map((c) => c.name);
  }
  return ds.refCols[table];
}

async function dsRenderFk() {
  const d = ds.design;
  const tables = (cache.tables[ds.conn + '|' + ds.db] || []).filter((t) => t.table_type === 'BASE TABLE').map((t) => t.name);
  const pgm = dsPg();
  const rules = pgm ? ['NO ACTION', 'RESTRICT', 'CASCADE', 'SET NULL', 'SET DEFAULT'] : ['RESTRICT', 'CASCADE', 'SET NULL', 'NO ACTION'];
  const defRule = pgm ? 'NO ACTION' : 'RESTRICT';
  const refs = await Promise.all(d.fks.map((f) => refColumns(f.ref_table).catch(() => [])));
  if (ds.tab !== 'fk') return;
  $('ds-tab').innerHTML = `
    <div class="actions tight" style="margin-bottom:10px"><button class="btn small primary" id="ds-add-fk">+ Foreign Key</button>
      <span class="hint">${esc(L('Menjaga relasi antar tabel. Saat disimpan, server memeriksa seluruh data; gagal bila ada baris yatim (data tidak diubah).', 'Enforces table relationships. Server validates existing rows on save; fails cleanly if orphan rows exist.'))}</span></div>
    <div class="table-wrap"><table class="grid-edit">
      <thead><tr><th>${esc(L('Nama', 'Name'))}</th><th>${esc(L('Kolom', 'Columns'))}</th><th>${esc(L('Tabel referensi', 'Reference table'))}</th><th>${esc(L('Kolom referensi', 'Reference columns'))}</th><th>ON DELETE</th><th>ON UPDATE</th><th></th></tr></thead>
      <tbody id="ds-fk">${d.fks.map((f, i) => `<tr data-i="${i}" class="${f.original ? '' : 'new'}">
        <td><input class="nm" data-f="name" value="${esc(f.name)}"></td>
        <td>${colChips(f.columns, i, 'fkc')}</td>
        <td><select data-f="ref_table"><option value="">${esc(L('— pilih —', '— choose —'))}</option>${[...new Set([...tables, f.ref_table].filter(Boolean))].map((t) => `<option ${t === f.ref_table ? 'selected' : ''}>${esc(t)}</option>`).join('')}</select></td>
        <td><div class="chips">${f.ref_columns.map((c, j) => `<span class="chip"><span class="ord">${j + 1}.</span>${esc(c)}<button data-rmref="${i}" data-j="${j}">✕</button></span>`).join('')}
          <select data-addref="${i}" style="max-width:150px"><option value="">${esc(L('+ kolom', '+ column'))}</option>${refs[i].map((c) => `<option>${esc(c)}</option>`).join('')}</select></div></td>
        <td><select data-f="on_delete">${rules.map((r) => `<option ${r === (f.on_delete || defRule) ? 'selected' : ''}>${r}</option>`).join('')}</select></td>
        <td><select data-f="on_update">${rules.map((r) => `<option ${r === (f.on_update || defRule) ? 'selected' : ''}>${r}</option>`).join('')}</select></td>
        <td><button class="btn icon ghost danger" data-del="${i}">✕</button></td>
      </tr>`).join('') || `<tr><td colspan="7" class="muted">${esc(L('Belum ada foreign key.', 'No foreign keys yet.'))}</td></tr>`}</tbody>
    </table></div>`;
  enhanceNames($('ds-fk'), 'select[data-add], select[data-addref]', 150);
  enhanceNames($('ds-fk'), 'select[data-f="ref_table"]');
  $('ds-add-fk').onclick = () => {
    let n = 1;
    while (d.fks.some((f) => f.name === `fk_${d.name}_${n}`)) n++;
    d.fks.push({ name: `fk_${d.name}_${n}`, original: null, columns: [], ref_table: '', ref_columns: [], on_delete: defRule, on_update: defRule });
    dsRender();
  };
  const tb = $('ds-fk');
  tb.addEventListener('change', safe(async (e) => {
    const el = e.target, i = Number(el.closest('tr')?.dataset.i);
    const f = d.fks[i];
    if (el.dataset.add === 'fkc' && el.value) d.fks[el.dataset.o].columns.push(el.value);
    else if (el.dataset.addref != null && el.value) f.ref_columns.push(el.value);
    else if (el.dataset.f === 'ref_table') { f.ref_table = el.value; f.ref_columns = []; }
    else if (el.dataset.f) f[el.dataset.f] = el.value.trim();
    else return;
    dsRender();
  }));
  tb.addEventListener('click', (e) => {
    const rm = e.target.closest('[data-rm]'), rr = e.target.closest('[data-rmref]'), del = e.target.closest('[data-del]');
    if (rm) d.fks[rm.dataset.o].columns.splice(Number(rm.dataset.j), 1);
    else if (rr) d.fks[rr.dataset.rmref].ref_columns.splice(Number(rr.dataset.j), 1);
    else if (del) d.fks.splice(Number(del.dataset.del), 1);
    else return;
    dsRender();
  });
}

/* ---------- Tab Opsi ---------- */
function dsRenderOpt() {
  const d = ds.design, m = ds.meta || { engines: [], collations: [] };
  if (dsPg()) {
    $('ds-tab').innerHTML = `
      <div class="grid3"><label>${esc(L('Komentar tabel', 'Table comment'))}<input id="ds-comment" value="${esc(d.comment)}" placeholder="${esc(L('keterangan tabel', 'table notes'))}"></label></div>
      ${ds.meta ? `<p class="hint">Server: ${esc(ds.meta.server.version)}</p>` : ''}
      <p class="hint">${esc(L('Perubahan struktur dijalankan dalam satu transaksi: bila satu langkah gagal, semuanya dibatalkan. Urutan kolom di server tidak bisa diubah.', 'Structure changes run in a single transaction: if any step fails, everything is rolled back. Column order on the server cannot be changed.'))}</p>`;
    $('ds-comment').oninput = (e) => { d.comment = e.target.value; dsDirty(); };
    return;
  }
  const engines = [...new Set([...m.engines.map(([e]) => e), d.engine].filter(Boolean))];
  $('ds-tab').innerHTML = `
    <div class="grid3">
      <label>Engine <span class="hint">${esc(L('InnoDB disarankan', 'InnoDB recommended'))}</span><select id="ds-engine">${engines.map((e) => `<option ${e === d.engine ? 'selected' : ''}>${esc(e)}</option>`).join('')}</select></label>
      <label>${esc(L('Collation default', 'Default collation'))} <span class="hint">${esc(L('untuk kolom teks baru', 'for new text columns'))}</span><select id="ds-coll" class="combo"><option value="">${esc(L('(ikut default database)', '(database default)'))}</option>${m.collations.map(([n, cs]) => `<option value="${esc(n)}" ${n === d.collation ? 'selected' : ''}>${esc(n)} — ${esc(cs)}</option>`).join('')}</select></label>
      <label>${esc(L('Komentar tabel', 'Table comment'))}<input id="ds-comment" value="${esc(d.comment)}" placeholder="${esc(L('keterangan tabel', 'table notes'))}"></label>
    </div>
    ${ds.meta ? `<p class="hint">Server: ${esc(ds.meta.server.version)}</p>` : ''}`;
  enhanceCombo($('ds-coll'));
  $('ds-engine').onchange = (e) => { d.engine = e.target.value; dsDirty(); };
  $('ds-coll').addEventListener('change', (e) => { d.collation = e.target.value; dsDirty(); });
  $('ds-comment').oninput = (e) => { d.comment = e.target.value; dsDirty(); };
}

/* ---------- Tab DDL & Data ---------- */
async function dsRenderDdl() {
  const d = ds.design;
  $('ds-tab').innerHTML = `<div class="muted">${esc(L('Memuat…', 'Loading…'))}</div>`;
  let html;
  try {
    if (d.original && !isDirty()) {
      const sql = await api('show_create', { connId: ds.conn, dbName: ds.db, table: d.original });
      html = `<p class="hint">${L('Struktur saat ini di server (<code>SHOW CREATE TABLE</code>):', 'Current schema on server (<code>SHOW CREATE TABLE</code>):')}</p><div class="pre-wrap"><pre id="ds-ddl">${esc(sql)}</pre><button class="btn small copy" id="ds-copy">${esc(tt('common.copy', null, 'Salin'))}</button></div>`;
    } else {
      const p = await api('designer_plan', { connId: ds.conn, dbName: ds.db, design: d });
      html = `<p class="hint">${esc(d.original ? L('SQL yang akan dijalankan untuk perubahan saat ini:', 'SQL to execute for current changes:') : L('SQL untuk membuat tabel ini:', 'SQL to create this table:'))}</p>
        <div class="pre-wrap"><pre id="ds-ddl">${esc(p.statements.join(';\n\n') + (p.statements.length ? ';' : L('-- tidak ada perubahan', '-- no changes')))}</pre><button class="btn small copy" id="ds-copy">${esc(tt('common.copy', null, 'Salin'))}</button></div>`;
    }
  } catch (e) { html = `<div class="callout err">${esc(e)}</div>`; }
  if (ds.tab !== 'ddl') return;
  $('ds-tab').innerHTML = html;
  $('ds-copy')?.addEventListener('click', () => navigator.clipboard.writeText($('ds-ddl').textContent).then(() => toast(L('SQL disalin.', 'SQL copied.')), () => fail(L('Gagal menyalin.', 'Copy failed.'))));
}

async function dsRenderData() {
  const d = ds.design;
  if (!d.original) { $('ds-tab').innerHTML = `<div class="muted">${esc(L('Simpan tabel dulu untuk melihat data.', 'Save the table first to view rows.'))}</div>`; return; }
  return dataView('ds-tab', d.original, () => ds.tab === 'data', dsRenderData);
}

/* Kolom yang semua nilainya angka → rata kanan. */
function numericCols(columns, rows) {
  return columns.map((_, c) => {
    let seen = 0;
    for (const r of rows) {
      const v = r[c];
      if (v == null || v === '') continue;
      if (!/^-?\d+(\.\d+)?(e[-+]?\d+)?$/i.test(v)) return false;
      seen++;
    }
    return seen > 0;
  });
}
const cellText = (v, max = 160) => (v.length > max ? v.slice(0, max) + '…' : v);
/* Sel tabel data: satu baris, terpotong rapi, nilai lengkap di tooltip. */
function dataCell(v, isNum, extraCls = '', attrs = '') {
  if (v == null) return `<td class="null ${extraCls}" ${attrs}>NULL</td>`;
  const one = v.replace(/\s*\n\s*/g, ' ⏎ ');
  return `<td class="mono ${isNum ? 'num' : ''} ${extraCls}" title="${esc(v.length > 4000 ? v.slice(0, 4000) + '…' : v)}" ${attrs}>${esc(cellText(one))}</td>`;
}

function attachColResize(tableEl) {
  if (!tableEl) return;
  let moved = false;
  tableEl._wasResizing = () => moved;
  $$('thead th', tableEl).forEach((th) => {
    if (th.classList.contains('rn') || !th.textContent.trim()) return;
    if (th.querySelector('.col-resizer')) return;
    const h = document.createElement('span');
    h.className = 'col-resizer';
    h.title = L('Seret untuk mengubah lebar kolom', 'Drag to resize column width');
    th.appendChild(h);
    h.addEventListener('mousedown', (e) => {
      e.preventDefault();
      e.stopPropagation();
      moved = false;
      if (!tableEl.classList.contains('col-resized')) {
        $$('thead th', tableEl).forEach((c) => { c.style.width = `${Math.max(44, Math.round(c.getBoundingClientRect().width))}px`; });
        tableEl.classList.add('col-resized');
      }
      const startX = e.clientX;
      const startW = th.getBoundingClientRect().width;
      const onMove = (ev) => {
        moved = true;
        th.style.width = `${Math.max(60, Math.round(startW + ev.clientX - startX))}px`;
      };
      const onUp = () => {
        document.removeEventListener('mousemove', onMove);
        document.removeEventListener('mouseup', onUp);
        setTimeout(() => { moved = false; }, 40);
      };
      document.addEventListener('mousemove', onMove);
      document.addEventListener('mouseup', onUp);
    });
  });
}

async function pickSaveTabularPath(fileFmt, baseName) {
  const dir = await api('default_export_dir').catch(() => '');
  const clean = (baseName || 'data').replace(/[^\w.-]/g, '_');
  const def = joinPath(dir, `${clean}_${dumpStamp()}.${fileFmt}`);
  const filters = fileFmt === 'xlsx' ? [{ name: 'Excel (.xlsx)', extensions: ['xlsx'] }] : [{ name: 'CSV (.csv)', extensions: ['csv'] }];
  const picked = await nativeFileDialog('save', { title: L(`Simpan sebagai ${fileFmt.toUpperCase()}`, `Save as ${fileFmt.toUpperCase()}`), defaultPath: def, filters });
  if (picked) return picked;
  const ok = await dialog({
    title: L(`Simpan sebagai ${fileFmt.toUpperCase()}`, `Save as ${fileFmt.toUpperCase()}`),
    body: trPathField('txp-path', def),
    yes: tt('common.save', null, 'Simpan'),
  });
  if (!ok) return null;
  const p = $('txp-path').value.trim();
  if (!p) throw L('Path file wajib diisi.', 'File path is required.');
  return p;
}

async function exportRowsViaDialog(fileFmt, columns, rows, baseName) {
  const path = await pickSaveTabularPath(fileFmt, baseName);
  if (!path) return;
  let r;
  try {
    r = await api('export_rows_tabular', { spec: { path, format: fileFmt, sheet_name: baseName || L('Hasil', 'Results'), delimiter: ',', bom: true, columns, rows, overwrite: false } });
  } catch (e) {
    if (!/sudah ada|already exists/i.test(String(e))) throw e;
    if (!(await dialog({ title: L('Timpa file?', 'Overwrite file?'), body: `<p>${esc(String(e))} ${esc(L('Timpa file tersebut?', 'Overwrite that file?'))}</p>`, yes: L('Timpa', 'Overwrite'), danger: true }))) return;
    r = await api('export_rows_tabular', { spec: { path, format: fileFmt, sheet_name: baseName || L('Hasil', 'Results'), delimiter: ',', bom: true, columns, rows, overwrite: true } });
  }
  toast(L(`${fmt(r.rows)} baris diekspor ke ${r.path} (${bytes(r.bytes)}).`, `Exported ${fmt(r.rows)} row(s) to ${r.path} (${bytes(r.bytes)}).`), 'ok');
}

async function exportTableViaDialog(fileFmt, connId, dbName, table, opts = {}) {
  const path = await pickSaveTabularPath(fileFmt, table);
  if (!path) return;
  const spec = {
    conn_id: connId, db_name: dbName, table, path, format: fileFmt,
    delimiter: ',', bom: true,
    where_clause: opts.where_clause || '',
    sort_col: opts.sort_col || '', sort_dir: opts.sort_dir || '',
    filter_col: opts.filter_col || '', filter_op: opts.filter_op || '', filter_val: opts.filter_val || '',
    overwrite: false,
  };
  showProgress(`Export ${fileFmt.toUpperCase()}…`, `${dbName}.${table}`);
  let r;
  try {
    r = await api('export_table_tabular', { spec });
  } catch (e) {
    if (!/sudah ada|already exists/i.test(String(e))) throw e;
    hideProgress();
    if (!(await dialog({ title: L('Timpa file?', 'Overwrite file?'), body: `<p>${esc(String(e))} ${esc(L('Timpa file tersebut?', 'Overwrite that file?'))}</p>`, yes: L('Timpa', 'Overwrite'), danger: true }))) return;
    showProgress(`Export ${fileFmt.toUpperCase()}…`, `${dbName}.${table}`);
    r = await api('export_table_tabular', { spec: { ...spec, overwrite: true } });
  } finally {
    hideProgress();
  }
  toast(L(`${fmt(r.rows)} baris (${fmt(r.columns)} kolom) diekspor ke ${r.path} (${bytes(r.bytes)}).`, `Exported ${fmt(r.rows)} row(s) (${fmt(r.columns)} columns) to ${r.path} (${bytes(r.bytes)}).`), 'ok');
}

/* ------------------------------------------------------------- Value Viewer / JSON Inspector */
const valState = { mode: 'text', isNull: false, editable: false, nullable: false, onApply: null, activeTd: null };

function closeValueInspector() {
  const dr = $('val-drawer');
  if (dr) dr.hidden = true;
  if (valState.activeTd) {
    valState.activeTd.classList.remove('cell-inspected');
    valState.activeTd = null;
  }
  valState.onApply = null;
}

function valTryParseJson(raw) {
  const s = String(raw ?? '').trim();
  if (!s || (s[0] !== '{' && s[0] !== '[')) return { ok: false };
  try {
    return { ok: true, parsed: JSON.parse(s) };
  } catch (e) {
    return { ok: false, err: e.message };
  }
}

function valSyncUi() {
  const ta = $('val-ta'), errEl = $('val-json-err');
  if (!ta) return;
  $$('#val-mode-seg [data-vmode]').forEach((b) => b.classList.toggle('active', b.dataset.vmode === valState.mode));
  const isJson = valState.mode === 'json';
  $('val-pretty').hidden = !isJson;
  $('val-minify').hidden = !isJson;
  ta.disabled = valState.editable && valState.isNull;
  if (valState.editable && valState.isNull) {
    ta.value = '';
    ta.placeholder = 'NULL';
    if (errEl) errEl.hidden = true;
  } else {
    ta.placeholder = '';
    if (isJson && ta.value.trim()) {
      const check = valTryParseJson(ta.value);
      if (!check.ok && check.err && errEl) {
        errEl.textContent = tt('val.invalid_json', { err: check.err }, `JSON tidak valid: ${check.err}`);
        errEl.hidden = false;
      } else if (errEl) {
        errEl.hidden = true;
      }
    } else if (errEl) {
      errEl.hidden = true;
    }
  }
}

function openValueInspector({ col, rowNum, value, editable = false, nullable = false, onApply = null, td = null }) {
  const dr = $('val-drawer'), ta = $('val-ta');
  if (!dr || !ta) return;
  if (valState.activeTd && valState.activeTd !== td) valState.activeTd.classList.remove('cell-inspected');
  valState.activeTd = td || null;
  if (td) td.classList.add('cell-inspected');

  valState.editable = Boolean(editable);
  valState.nullable = Boolean(nullable);
  valState.onApply = onApply;
  valState.isNull = value == null;

  $('val-col').textContent = `${col || 'Value'}${rowNum != null ? ` · #${fmt(rowNum)}` : ''}`;
  const jsonCheck = value != null ? valTryParseJson(value) : { ok: false };
  valState.mode = jsonCheck.ok ? 'json' : 'text';
  ta.readOnly = !valState.editable;
  ta.value = value == null ? '' : (jsonCheck.ok ? JSON.stringify(jsonCheck.parsed, null, 2) : String(value));

  const metaParts = [];
  if (value == null) metaParts.push('NULL');
  else {
    const rawStr = String(value);
    metaParts.push(`${fmt(rawStr.length)} chars`);
    if (jsonCheck.ok) {
      const cnt = Array.isArray(jsonCheck.parsed) ? `${fmt(jsonCheck.parsed.length)} items` : `${fmt(Object.keys(jsonCheck.parsed).length)} keys`;
      metaParts.push(`JSON (${cnt})`);
    } else {
      const lines = rawStr.split('\n').length;
      if (lines > 1) metaParts.push(`${fmt(lines)} lines`);
    }
  }
  if (!valState.editable) metaParts.push(tt('val.readonly', null, '🔒 Hanya baca'));
  $('val-meta').textContent = metaParts.join(' · ');

  $('val-foot').hidden = !valState.editable;
  if ($('val-null')) {
    $('val-null').checked = valState.isNull;
    $('val-null').disabled = !valState.nullable;
  }
  valSyncUi();
  dr.hidden = false;
}

$('val-close')?.addEventListener('click', closeValueInspector);
$('val-cancel')?.addEventListener('click', closeValueInspector);
$('val-wrap')?.addEventListener('change', (e) => { $('val-ta')?.classList.toggle('nowrap', !e.target.checked); });
$('val-mode-seg')?.addEventListener('click', (e) => {
  const b = e.target.closest('[data-vmode]');
  if (!b) return;
  valState.mode = b.dataset.vmode;
  if (valState.mode === 'json' && !valState.isNull) {
    const res = valTryParseJson($('val-ta').value);
    if (res.ok) $('val-ta').value = JSON.stringify(res.parsed, null, 2);
  }
  valSyncUi();
});
$('val-pretty')?.addEventListener('click', () => {
  const ta = $('val-ta');
  const res = valTryParseJson(ta.value);
  if (!res.ok) {
    try { JSON.parse(ta.value); } catch (e) { fail(tt('val.invalid_json', { err: e.message }, e.message)); }
    return;
  }
  ta.value = JSON.stringify(res.parsed, null, 2);
  valSyncUi();
});
$('val-minify')?.addEventListener('click', () => {
  const ta = $('val-ta');
  const res = valTryParseJson(ta.value);
  if (!res.ok) {
    try { JSON.parse(ta.value); } catch (e) { fail(tt('val.invalid_json', { err: e.message }, e.message)); }
    return;
  }
  ta.value = JSON.stringify(res.parsed);
  valSyncUi();
});
$('val-copy')?.addEventListener('click', () => {
  const txt = valState.editable && valState.isNull ? 'NULL' : ($('val-ta')?.value ?? '');
  copyText(txt, tt('common.copied', null, '✓ Tersalin'));
});
$('val-null')?.addEventListener('change', (e) => {
  valState.isNull = e.target.checked;
  valSyncUi();
});
$('val-ta')?.addEventListener('input', () => {
  if (valState.mode === 'json') valSyncUi();
});
$('val-apply')?.addEventListener('click', () => {
  if (!valState.editable || typeof valState.onApply !== 'function') return;
  const out = valState.isNull ? null : $('val-ta').value;
  const ok = valState.onApply(out);
  if (ok !== false) {
    closeValueInspector();
    toast(tt('val.applied', null, 'Nilai diterapkan ke sel.'), 'ok');
  }
});

function dsGridCellValue(td) {
  const page = ds.dataPage, g = ds.dataGrid, c = Number(td.dataset.dc);
  if (td.dataset.dn != null) { const nr = g.added[Number(td.dataset.dn)]; return nr && Object.prototype.hasOwnProperty.call(nr, c) ? nr[c] : undefined; }
  const r = Number(td.dataset.dr);
  return g.edits[r] && Object.prototype.hasOwnProperty.call(g.edits[r], c) ? g.edits[r][c] : page.rows[r][c];
}

function dsGridSet(td, val, focusNext) {
  const page = ds.dataPage, g = ds.dataGrid, c = Number(td.dataset.dc);
  const col = page?.edit?.columns?.[c];
  if (!page?.edit || !col) return false;
  if (val === null && !col.nullable) { fail(L(`Kolom ${col.name} tidak boleh NULL.`, `Column ${col.name} cannot be NULL.`)); return false; }
  let key;
  if (td.dataset.dn != null) { const n = Number(td.dataset.dn); g.added[n][c] = val; key = `[data-dn="${n}"][data-dc="${c}"]`; }
  else {
    const r = Number(td.dataset.dr);
    g.edits[r] = g.edits[r] || {};
    if (val === page.rows[r][c]) delete g.edits[r][c]; else g.edits[r][c] = val;
    key = `[data-dr="${r}"][data-dc="${c}"]`;
  }
  dsPaintDataView();
  const cells = $$('#dg-body td.ce');
  const cur = document.querySelector('#dg-body td' + key);
  const i = cells.indexOf(cur);
  const target = focusNext ? cells[i + 1] || cur : cur;
  target?.focus();
  if (focusNext && target && target !== cur) dsOpenCellEditor(target);
  return true;
}

function dsOpenCellEditor(td) {
  if (td.querySelector('.cell-ed')) return;
  const page = ds.dataPage, c = Number(td.dataset.dc), col = page?.edit?.columns?.[c];
  if (!col) return;
  const cur = dsGridCellValue(td);
  const text = cur == null ? '' : cur;
  const multi = text.includes('\n') || text.length > 80 || /text|json/i.test(col.data_type);
  td.classList.add('editing');
  td.innerHTML = `<div class="cell-ed">${multi ? '<textarea></textarea>' : '<input>'}${col.nullable ? '<button class="btn" data-null title="Set NULL">NULL</button>' : ''}</div>`;
  const inp = td.querySelector('input,textarea');
  inp.value = text;
  inp.placeholder = cur == null ? 'NULL' : '';
  inp.title = `${col.name} · ${col.data_type}${col.nullable ? '' : ' · NOT NULL'}${multi ? L(' · ⌘↵ / Ctrl↵ simpan', ' · ⌘↵ / Ctrl↵ commit') : ''}`;
  inp.focus();
  inp.select();
  let done = false;
  const commit = (next) => { if (done) return; done = true; dsGridSet(td, inp.value, next); };
  const cancel = () => { if (done) return; done = true; dsPaintDataView(); document.querySelector(`#dg-body td[data-dc="${c}"]${td.dataset.dn != null ? `[data-dn="${td.dataset.dn}"]` : `[data-dr="${td.dataset.dr}"]`}`)?.focus(); };
  inp.addEventListener('keydown', (ev) => {
    ev.stopPropagation();
    if (ev.key === 'Escape') { ev.preventDefault(); cancel(); }
    else if (ev.key === 'Tab') { ev.preventDefault(); commit(true); }
    else if (ev.key === 'Enter' && (!multi || isMod(ev))) { ev.preventDefault(); commit(false); }
  });
  inp.addEventListener('blur', () => setTimeout(() => { if (!done && !td.contains(document.activeElement)) commit(false); }, 120));
  td.querySelector('[data-null]')?.addEventListener('mousedown', (ev) => { ev.preventDefault(); done = true; dsGridSet(td, null); });
}

async function dsGridSave() {
  const ctx = ds.dataCtx, page = ds.dataPage, g = ds.dataGrid, e = page?.edit;
  if (!ctx || !page || !e) return;
  const name = (c) => e.columns[c].name;
  const keyOf = (r) => e.key_idx.map((i) => page.rows[r][i]);
  const changes = [];
  for (const [r, cols] of Object.entries(g.edits)) {
    const ri = Number(r);
    if (g.del.has(ri) || !Object.keys(cols).length) continue;
    changes.push({ op: 'update', key: keyOf(ri), set: Object.entries(cols).map(([c, v]) => [name(c), v]), orig: Object.keys(cols).map((c) => [name(c), page.rows[ri][c]]) });
  }
  for (const nr of g.added) {
    const missing = e.columns.filter((c, i) => c.editable && !c.has_default && !Object.prototype.hasOwnProperty.call(nr, i)).map((c) => c.name);
    if (missing.length) return fail(L(`Baris baru: kolom wajib belum diisi — ${missing.join(', ')}.`, `New row: required columns missing — ${missing.join(', ')}.`));
    changes.push({ op: 'insert', set: Object.entries(nr).map(([c, v]) => [name(c), v]) });
  }
  for (const r of g.del) changes.push({ op: 'delete', key: keyOf(r) });
  if (!changes.length) return toast(L('Tidak ada perubahan.', 'No changes.'));

  const inTxHere = ds.dataTx.active && ds.dataTx.conn === ds.conn && ds.dataTx.db === ds.db && ds.dataTx.table === ctx.table;
  const spec = {
    conn_id: ds.conn, schema: e.schema, table: e.table, key: e.key, changes,
    confirmed: false, session: inTxHere ? ds.dataTx.session : null,
  };
  const plan = await api('grid_apply', { spec });
  const risky = g.del.size > 0 || (e.engine && !['InnoDB', 'PostgreSQL', 'SQLite'].includes(e.engine));
  const ok = await dialog({
    title: inTxHere
      ? L(`Terapkan ${changes.length} perubahan ke transaksi ${e.table}?`, `Apply ${changes.length} change(s) to ${e.table} transaction?`)
      : L(`Simpan ${changes.length} perubahan ke ${e.table}?`, `Save ${changes.length} change(s) to ${e.table}?`),
    wide: true,
    body: `<div class="issues" style="margin-bottom:10px">${plan.warnings.map((w) => `<div class="issue ${/DIHAPUS|non-transaksional/.test(w) ? 'error' : 'info'}" style="grid-template-columns:1fr"><span>${esc(w)}</span></div>`).join('')}</div>
      <p class="small muted">${esc(inTxHere
        ? L('Dijalankan dalam transaksi terbuka (SAVEPOINT). Perubahan bisa dibatalkan dengan Rollback sebelum Commit.', 'Executed inside your open transaction (SAVEPOINT). You can Rollback before Commit.')
        : L('Dijalankan dalam satu transaksi (strict mode). Bila ada baris yang sudah diubah orang lain sejak dimuat, semua dibatalkan.', 'Executed in a single strict-mode transaction. If a row was concurrently modified, the entire batch rolls back.'))}</p>
      <pre>${esc(plan.statements.join(';\n') + ';')}</pre>`,
    ack: risky ? L('Saya sudah memeriksa perubahan di atas.', 'I have reviewed the changes above.') : null,
    yes: inTxHere ? L('Terapkan ke Transaksi', 'Apply to Transaction') : tt('common.save', null, 'Simpan'),
    danger: risky,
  });
  if (!ok) return;
  spec.confirmed = true;
  const btn = $('dg-save');
  btn && (btn.disabled = true, btn.classList.add('busy'));
  let res;
  try { res = await api('grid_apply', { spec }); }
  catch (err) {
    await dialog({ title: L('Perubahan tidak disimpan', 'Changes not saved'), wide: true, hideNo: true, yes: tt('common.close', null, 'Tutup'), body: `<div class="callout err" style="white-space:pre-wrap">${esc(err)}</div>` });
    if (btn?.isConnected) { btn.disabled = false; btn.classList.remove('busy'); }
    return;
  }
  if (inTxHere) {
    ds.dataTx.applied += res.applied;
    toast(L(`${res.applied} perubahan diterapkan ke transaksi ${e.table} — tekan Commit untuk permanen atau Rollback untuk membatalkan.`, `${res.applied} change(s) applied in transaction for ${e.table} — press Commit to save permanently or Rollback to undo.`), 'ok');
  } else {
    toast(L(`${res.applied} perubahan tersimpan ke ${e.table}.`, `${res.applied} change(s) saved to ${e.table}.`), 'ok');
  }
  ds.dataGrid = dsNewDataGrid(true);
  await dataView(ctx.targetId, ctx.table, ctx.stillHere, ctx.rerender);
}

function dsPaintDataView() {
  const ctx = ds.dataCtx, page = ds.dataPage;
  if (!ctx || !page || !ctx.stillHere() || !$(ctx.targetId)) return;
  const { targetId, table, stillHere, rerender } = ctx;
  const limit = ls.get('data.limit', 100);
  const g = ds.dataGrid, e = page.edit, editing = !!(e && g.editing);
  const locked = new Set((page.locked_cells || []).map(([r, c]) => r + ':' + c));
  const inTxHere = ds.dataTx.active && ds.dataTx.conn === ds.conn && ds.dataTx.db === ds.db && ds.dataTx.table === table;
  const transactional = !e?.engine || ['InnoDB', 'PostgreSQL', 'SQLite'].includes(e.engine);

  const est = (cache.tables[ds.conn + '|' + ds.db] || []).find((t) => t.name === table)?.rows_estimate;
  const types = Object.fromEntries((ds.design?.columns || []).map((c) => [c.name, c.data_type + (c.length ? `(${c.length})` : '')]));
  const num = numericCols(page.columns, page.rows);
  const from = page.rows.length ? page.offset + 1 : 0, to = page.offset + page.rows.length;
  const hasFilter = !!(ds.dataFilterVal || ds.dataFilterOp === 'is_null' || ds.dataFilterOp === 'not_null');
  const fops = [
    ['contains', L('mengandung', 'contains')],
    ['starts', L('diawali', 'starts with')],
    ['eq', L('sama dengan (=)', 'equals (=)')],
    ['neq', L('tidak sama (!=)', 'not equal (!=)')],
    ['gt', L('lebih dari (>)', 'greater than (>)')],
    ['lt', L('kurang dari (<)', 'less than (<)')],
    ['is_null', 'IS NULL'],
    ['not_null', 'IS NOT NULL'],
  ];
  const needVal = ds.dataFilterOp !== 'is_null' && ds.dataFilterOp !== 'not_null';

  let txBanner = '';
  if (inTxHere) {
    txBanner = `<div class="callout warn" id="dg-tx-banner" style="display:flex;align-items:center;gap:8px;flex-wrap:wrap;margin-bottom:8px">
      <span>⏳ <b>${esc(L('TRANSAKSI TERBUKA', 'OPEN TRANSACTION'))}</b> · <span class="mono">${esc(table)}</span> · ${ds.dataTx.applied ? `${fmt(ds.dataTx.applied)} ${esc(L('perubahan belum di-Commit', 'uncommitted change(s)'))}` : esc(L('perubahan ditahan hingga Commit / Rollback', 'changes held until Commit / Rollback'))}</span>
      <span class="spacer"></span>
      <button type="button" class="btn small go" id="dg-tx-commit">✓ Commit</button>
      <button type="button" class="btn small danger" id="dg-tx-rollback">↩ Rollback</button>
    </div>`;
  }

  let gridBar = '';
  if (!e) {
    gridBar = `<span class="hint" title="${esc(page.edit_reason || '')}">🔒 ${esc((page.edit_reason || L('Hanya baca', 'Read-only')).replace(/^(Hanya baca|Read-only): /, L('Hanya baca — ', 'Read-only — ')))}</span>`;
  } else if (!editing) {
    gridBar = `<button class="btn small" type="button" id="dg-edit">${esc(L('✎ Edit data', '✎ Edit rows'))}</button>
      <button class="btn small ghost" type="button" id="dg-tx-begin" ${inTxHere || !transactional ? 'disabled' : ''} title="${esc(transactional ? L('Mulai transaksi manual (bisa Commit & Rollback seperti Navicat)', 'Start manual transaction (Commit & Rollback like Navicat)') : L(`Engine ${e.engine} non-transaksional — tidak mendukung Rollback`, `${e.engine} is non-transactional — Rollback unsupported`))}">${esc(L('🔒 Mulai Transaksi', '🔒 Start Transaction'))}</button>
      <span class="hint">${esc(L('tabel', 'table'))} <code>${esc(e.schema)}.${esc(e.table)}</code> · ${esc(L('kunci', 'key'))} <code>${esc(e.key.join(', '))}</code>${e.engine && !transactional ? ` · <span class="danger-text">${esc(e.engine)} ${esc(L('non-transaksional', 'non-transactional'))}</span>` : ''}</span>`;
  } else {
    const n = dsDataRowsChanged();
    gridBar = `<span class="badge acc">${esc(L('✎ MODE EDIT ·', '✎ EDIT MODE ·'))} ${esc(e.table)}</span>
      <button class="btn small" type="button" id="dg-add">${esc(L('+ Baris', '+ Row'))}</button>
      ${!inTxHere ? `<button class="btn small ghost" type="button" id="dg-tx-begin" ${!transactional ? 'disabled' : ''} title="${esc(transactional ? L('Mulai transaksi manual (bisa Commit & Rollback seperti Navicat)', 'Start manual transaction (Commit & Rollback like Navicat)') : L(`Engine ${e.engine} non-transaksional — tidak mendukung Rollback`, `${e.engine} is non-transactional — Rollback unsupported`))}">${esc(L('🔒 Mulai Transaksi', '🔒 Start Transaction'))}</button>` : ''}
      <span class="spacer"></span>
      <span class="small ${n ? '' : 'muted'}">${esc(n ? L(`${n} baris berubah`, `${n} row(s) changed`) : L('Klik dua kali sel untuk mengedit', 'Double-click a cell to edit'))}</span>
      <button class="btn small ghost" type="button" id="dg-revert" ${n ? '' : 'disabled'}>${esc(L('Batalkan perubahan', 'Discard changes'))}</button>
      <button class="btn small go" type="button" id="dg-save" ${n ? '' : 'disabled'}>${esc(inTxHere ? L('Terapkan ke Transaksi', 'Apply to Transaction') : L('Simpan perubahan', 'Save changes'))}</button>
      <button class="btn small" type="button" id="dg-done" ${inTxHere ? `disabled title="${esc(L('Commit atau Rollback transaksi untuk keluar dari mode edit', 'Commit or Rollback transaction to exit edit mode'))}"` : ''}>${esc(L('Selesai', 'Done'))}</button>`;
  }

  const colEditable = (c) => editing && e.columns[c]?.editable;
  const head = page.columns.map((c, i) => {
    const ind = page.sort_col === c ? `<span class="sort-ind">${page.sort_dir === 'DESC' ? '▼' : '▲'}</span>` : '';
    const ki = editing && e ? (e.key_idx.includes(i) ? `<span class="ki" title="${esc(L('Kolom kunci', 'Key column'))}">🔑</span>` : !e.columns[i]?.editable ? `<span class="ki" title="${esc(e.columns[i]?.reason || '')}">🔒</span>` : '') : '';
    return `<th class="sortable ${num[i] ? 'num' : ''}" data-sort="${esc(c)}" title="${esc((types[c] ? types[c] + ' · ' : '') + L('Klik untuk urutkan', 'Click to sort'))}">${esc(c)}${ki}${ind}${types[c] ? `<span class="ty">${esc(types[c].toLowerCase())}</span>` : ''}</th>`;
  }).join('');

  const body = page.rows.map((row, r) => {
    const del = editing && g.del.has(r);
    const tds = row.map((v, c) => {
      const ed = editing && g.edits[r] && Object.prototype.hasOwnProperty.call(g.edits[r], c);
      const val = ed ? g.edits[r][c] : v;
      const can = colEditable(c) && !locked.has(r + ':' + c) && !del;
      return dataCell(val, num[c], `${can ? 'ce' : editing ? 'lk' : ''} ${ed ? 'chg' : ''}`, `data-dr="${r}" data-dc="${c}"${can ? ' tabindex="0"' : ''}`);
    }).join('');
    const act = editing ? `<td class="act"><button type="button" class="btn icon ghost" data-dgdel="${r}" title="${esc(del ? L('Batal hapus', 'Undo delete') : L('Tandai hapus', 'Mark for delete'))}">${del ? '↺' : '🗑'}</button></td>` : '';
    return `<tr class="${del ? 'rdel' : ''}">${act}<td class="rn">${fmt(page.offset + r + 1)}</td>${tds}</tr>`;
  }).join('');

  const added = editing ? g.added.map((nr, i) => `<tr class="radd"><td class="act"><button type="button" class="btn icon ghost" data-dgaddrm="${i}" title="${esc(L('Hapus baris baru', 'Remove new row'))}">✕</button></td><td class="rn">+</td>${page.columns.map((_, c) => {
    const can = e.columns[c]?.editable;
    const has = Object.prototype.hasOwnProperty.call(nr, c);
    if (!can) return `<td class="lk muted small" data-dn="${i}" data-dc="${c}">${esc(e.columns[c]?.auto_increment ? L('otomatis', 'auto') : '—')}</td>`;
    return has ? dataCell(nr[c], num[c], 'ce chg', `tabindex="0" data-dn="${i}" data-dc="${c}"`) : `<td class="ce muted small" tabindex="0" data-dn="${i}" data-dc="${c}">${esc(e.columns[c].auto_increment ? L('otomatis', 'auto') : e.columns[c].has_default ? 'DEFAULT' : L('⚠ wajib', '⚠ required'))}</td>`;
  }).join('')}</tr>`).join('') : '';

  $(targetId).innerHTML = `
    <div class="data-filter-bar">
      <select id="ds-fcol" title="${esc(L('Kolom filter', 'Filter column'))}">
        <option value="">${esc(L('Semua kolom', 'All columns'))}</option>
        ${page.columns.map((c) => `<option value="${esc(c)}" ${c === ds.dataFilterCol ? 'selected' : ''}>${esc(c)}</option>`).join('')}
      </select>
      <select id="ds-fop" title="${esc(L('Operator filter', 'Filter operator'))}">
        ${fops.map(([k, l]) => `<option value="${k}" ${k === ds.dataFilterOp ? 'selected' : ''}>${l}</option>`).join('')}
      </select>
      <input id="ds-fval" value="${esc(ds.dataFilterVal)}" placeholder="${esc(L('Nilai filter…', 'Filter value…'))}" ${needVal ? '' : 'hidden'}>
      <button class="btn small primary" type="button" id="ds-fapply">${esc(L('Terapkan', 'Apply'))}</button>
      <button class="btn small ghost" type="button" id="ds-freset" ${hasFilter || ds.dataSortCol ? '' : 'disabled'}>Reset</button>
      ${page.total_filtered != null ? `<span class="badge info">${fmt(page.total_filtered)} ${esc(L('cocok', 'matches'))}</span>` : ''}
    </div>
    <div class="data-bar">
      <button class="btn small" id="ds-prev" ${ds.dataOffset ? '' : 'disabled'} title="${esc(L('Halaman sebelumnya', 'Previous page'))}">←</button>
      <span class="small"><b>${fmt(from)}–${fmt(to)}</b>${page.total_filtered != null ? ` <span class="muted">${esc(L('dari', 'of'))} ${fmt(page.total_filtered)} ${esc(L('cocok', 'matches'))}</span>` : est ? ` <span class="muted">${esc(L('dari ±', 'of ~'))}${fmt(Math.max(est, to))} ${esc(L('baris', 'rows'))}</span>` : ''}</span>
      <button class="btn small" id="ds-next" ${page.has_more ? '' : 'disabled'} title="${esc(L('Halaman berikutnya', 'Next page'))}">→</button>
      <label class="inline-label small muted">${esc(L('per halaman', 'per page'))}
        <select id="ds-limit" class="slim-select">${[50, 100, 250, 500, 1000].map((n) => `<option ${n === limit ? 'selected' : ''}>${n}</option>`).join('')}</select>
      </label>
      <span class="spacer"></span>
      ${!e ? `<span class="badge" title="${esc(page.edit_reason || L('Tab ini hanya membaca data', 'This tab is read-only'))}">${esc(tt('conn.ro_badge', null, 'HANYA BACA'))}</span>` : ''}
      <button class="btn small" id="ds-copy-page" ${page.rows.length ? '' : 'disabled'}>${esc(L('Salin halaman', 'Copy page'))}</button>
      <button class="btn small" id="ds-exp-csv" title="${esc(L('Ekspor seluruh hasil tabel/filter ini ke CSV', 'Export all matching rows to CSV'))}">CSV</button>
      <button class="btn small" id="ds-exp-xlsx" title="${esc(L('Ekspor seluruh hasil tabel/filter ini ke Excel (.xlsx)', 'Export all matching rows to Excel (.xlsx)'))}">Excel</button>
      <button class="btn small" id="ds-open-query" title="${esc(L('Buka di SQL Query — edit lewat editor SQL & transaksi', 'Open in SQL Query — edit with SQL editor & transactions'))}">${esc(L('⌨ Buka di SQL Query', '⌨ Open in SQL Query'))}</button>
    </div>
    ${txBanner}
    <div class="grid-bar">${gridBar}</div>
    <div class="table-wrap data"><table class="datagrid data-table ${editing ? 'editing-grid' : ''}">
      <thead><tr>${editing ? '<th></th>' : ''}<th class="rn">#</th>${head}</tr></thead>
      <tbody id="dg-body">${body}${added}${!page.rows.length && !g.added.length ? `<tr><td colspan="${page.columns.length + (editing ? 2 : 1)}" class="muted">${esc(L('Tidak ada data.', 'No data.'))}</td></tr>` : ''}</tbody>
    </table></div>
    <div class="hint small" style="margin-top:6px">${esc(tt(editing ? 'val.inspect_edit_hint' : 'val.inspect_hint', null, 'Klik sel untuk inspeksi JSON/teks lengkap'))}</div>`;

  const dt = $(targetId).querySelector('table.data-table');
  attachColResize(dt);
  const tb = $('dg-body');
  const openInspector = (td) => {
    if (td.querySelector('.cell-ed')) return;
    const c = Number(td.dataset.dc);
    const colName = page.columns[c];
    let val = null, rowNum = null;
    if (td.dataset.dn != null) {
      const nr = g.added[Number(td.dataset.dn)];
      val = nr && Object.prototype.hasOwnProperty.call(nr, c) ? nr[c] : null;
    } else if (td.dataset.dr != null) {
      const r = Number(td.dataset.dr);
      rowNum = page.offset + r + 1;
      const ed = editing && g.edits[r] && Object.prototype.hasOwnProperty.call(g.edits[r], c);
      val = ed ? g.edits[r][c] : page.rows[r]?.[c] ?? null;
    }
    const canEdit = editing && td.classList.contains('ce');
    const nullable = Boolean(e?.columns?.[c]?.nullable);
    openValueInspector({
      col: colName, rowNum, value: val, editable: canEdit, nullable, td,
      onApply: canEdit ? (nextVal) => dsGridSet(td, nextVal) : null,
    });
  };
  tb?.addEventListener('click', (ev) => {
    if (window.getSelection()?.toString()) return;
    const td = ev.target.closest('td[data-dr], td[data-dn]');
    if (td && (!editing || ev.altKey)) { openInspector(td); return; }
    if (!editing) return;
    const d = ev.target.closest('[data-dgdel]');
    if (d) { const r = Number(d.dataset.dgdel); g.del.has(r) ? g.del.delete(r) : g.del.add(r); dsPaintDataView(); return; }
    const rm = ev.target.closest('[data-dgaddrm]');
    if (rm) { g.added.splice(Number(rm.dataset.dgaddrm), 1); dsPaintDataView(); }
  });
  if (editing) {
    tb?.addEventListener('dblclick', (ev) => {
      const ce = ev.target.closest('td.ce');
      if (ce) { dsOpenCellEditor(ce); return; }
      const lk = ev.target.closest('td.lk');
      if (lk) openInspector(lk);
    });
    tb?.addEventListener('keydown', (ev) => {
      const td = ev.target.closest('td.ce');
      if (!td || ev.target !== td) return;
      if (ev.key === 'Enter') { ev.preventDefault(); dsOpenCellEditor(td); }
      else if (ev.key === 'Backspace' || ev.key === 'Delete') { ev.preventDefault(); dsGridSet(td, null); }
    });
  }

  $('dg-edit')?.addEventListener('click', () => {
    g.editing = true;
    dsPaintDataView();
    toast(L('Mode edit aktif. Klik dua kali sel untuk mengubah; perubahan baru tersimpan setelah disimpan.', 'Edit mode active. Double-click cells to edit; changes apply only after saving.'));
  });
  $('dg-done')?.addEventListener('click', async () => {
    if (!(await dsConfirmDiscardDataEdits())) return;
    ds.dataGrid = dsNewDataGrid(false);
    dsPaintDataView();
  });
  $('dg-revert')?.addEventListener('click', () => {
    ds.dataGrid = dsNewDataGrid(true);
    dsPaintDataView();
  });
  $('dg-add')?.addEventListener('click', () => {
    g.added.push({});
    dsPaintDataView();
    const last = $$('#dg-body tr.radd td.ce');
    last[0]?.focus();
  });
  $('dg-save')?.addEventListener('click', () => dsGridSave().catch(fail));

  $('dg-tx-begin')?.addEventListener('click', () => busy($('dg-tx-begin'), async () => {
    await api('tx_begin', { session: ds.dataTx.session, connId: ds.conn, dbName: ds.db });
    ds.dataTx = { active: true, session: ds.dataTx.session, conn: ds.conn, db: ds.db, table, applied: 0 };
    ds.dataGrid.editing = true;
    toast(L('Transaksi dimulai — perubahan yang diterapkan baru permanen setelah Commit dan bisa di-Rollback.', 'Transaction started — applied edits stay uncommitted until Commit and can be Rolled Back.'), 'ok');
    await dataView(targetId, table, stillHere, rerender);
  }));
  $('dg-tx-commit')?.addEventListener('click', () => busy($('dg-tx-commit'), async () => {
    if (dsDataPending() > 0) {
      return fail(L('Ada sel yang belum diterapkan. Klik "Terapkan ke Transaksi" atau "Batalkan perubahan" dulu sebelum Commit.', 'There are unstaged cell edits. Click "Apply to Transaction" or "Discard changes" before Commit.'));
    }
    const { lost } = await dsDataTxFinish(true);
    if (lost) {
      await dialog({ title: L('Transaksi sudah berakhir', 'Transaction already ended'), wide: true, hideNo: true, yes: tt('common.close', null, 'Tutup'), body: `<div class="callout err">${esc(L('Koneksi transaksi terputus sebelum Commit, sehingga server sudah membatalkan (ROLLBACK) semua perubahan di transaksi ini. Periksa data lalu terapkan ulang bila perlu.', 'The transaction connection dropped before Commit, so the server rolled back every change in it. Check the data and re-apply if needed.'))}</div>` });
    } else {
      toast(L('Transaksi di-Commit — seluruh perubahan disimpan permanen.', 'Transaction committed — all changes saved permanently.'), 'ok');
    }
    await dataView(targetId, table, stillHere, rerender);
  }));
  $('dg-tx-rollback')?.addEventListener('click', () => busy($('dg-tx-rollback'), async () => {
    if (ds.dataTx.applied > 0 || dsDataPending() > 0) {
      const ok = await dialog({
        title: L('Rollback semua perubahan di transaksi?', 'Roll back all changes in transaction?'),
        body: `<p>${L('Semua perubahan yang diterapkan sejak transaksi dimulai akan dibatalkan ke kondisi awal sebelum transaksi.', 'All changes applied since the transaction started will be rolled back to their pre-transaction state.')}</p>`,
        yes: L('Ya, Rollback', 'Yes, Rollback'), danger: true,
      });
      if (!ok) return;
    }
    const { warn } = await dsDataTxFinish(false);
    if (warn) {
      await dialog({ title: L('Peringatan Rollback', 'Rollback warning'), wide: true, hideNo: true, yes: tt('common.close', null, 'Tutup'), body: `<div class="callout warn">${esc(warn)}</div>` });
    } else {
      toast(L('Transaksi di-Rollback — semua perubahan dibatalkan.', 'Transaction rolled back — all changes undone.'), 'ok');
    }
    await dataView(targetId, table, stillHere, rerender);
  }));

  $$('th[data-sort]', dt).forEach((th) => th.addEventListener('click', async (e) => {
    if (e.target.closest('.col-resizer') || dt._wasResizing?.()) return;
    if (!(await dsConfirmDiscardDataEdits())) return;
    const col = th.dataset.sort;
    if (ds.dataSortCol !== col) { ds.dataSortCol = col; ds.dataSortDir = 'ASC'; }
    else if (ds.dataSortDir === 'ASC') { ds.dataSortDir = 'DESC'; }
    else { ds.dataSortCol = ''; ds.dataSortDir = ''; }
    ds.dataOffset = 0;
    rerender();
  }));

  const applyFilter = async () => {
    if (!(await dsConfirmDiscardDataEdits())) return;
    ds.dataFilterCol = $('ds-fcol').value;
    ds.dataFilterOp = $('ds-fop').value;
    ds.dataFilterVal = $('ds-fval').value;
    ds.dataOffset = 0;
    rerender();
  };
  $('ds-fop').onchange = async () => {
    const op = $('ds-fop').value;
    const need = op !== 'is_null' && op !== 'not_null';
    $('ds-fval').hidden = !need;
    if (!need) {
      if (!(await dsConfirmDiscardDataEdits())) return;
      ds.dataFilterCol = $('ds-fcol').value; ds.dataFilterOp = op; ds.dataOffset = 0; rerender();
    }
  };
  $('ds-fapply').onclick = () => applyFilter().catch(fail);
  $('ds-fval').addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.preventDefault(); applyFilter().catch(fail); } });
  $('ds-freset').onclick = async () => {
    if (!(await dsConfirmDiscardDataEdits())) return;
    ds.dataSortCol = ''; ds.dataSortDir = ''; ds.dataFilterCol = ''; ds.dataFilterOp = 'contains'; ds.dataFilterVal = '';
    ds.dataOffset = 0;
    rerender();
  };

  $('ds-prev').onclick = async () => { if (!(await dsConfirmDiscardDataEdits())) return; ds.dataOffset = Math.max(0, ds.dataOffset - limit); rerender(); };
  $('ds-next').onclick = async () => { if (!(await dsConfirmDiscardDataEdits())) return; ds.dataOffset += limit; rerender(); };
  $('ds-limit').onchange = async (e) => { if (!(await dsConfirmDiscardDataEdits())) { e.target.value = String(limit); return; } ls.set('data.limit', Number(e.target.value)); ds.dataOffset = 0; rerender(); };
  $('ds-copy-page').onclick = () => {
    const clean = (v) => (v == null ? 'NULL' : String(v).replace(/[\t\n\r]/g, ' '));
    const tsv = [page.columns.join('\t'), ...page.rows.map((r) => r.map(clean).join('\t'))].join('\n');
    navigator.clipboard.writeText(tsv).then(() => toast(L(`${fmt(page.rows.length)} baris disalin — bisa ditempel ke Excel/Numbers.`, `Copied ${fmt(page.rows.length)} row(s) — ready to paste into Excel/Numbers.`)), () => fail(L('Gagal menyalin.', 'Copy failed.')));
  };
  const expOpts = { sort_col: ds.dataSortCol, sort_dir: ds.dataSortDir, filter_col: ds.dataFilterCol, filter_op: ds.dataFilterOp, filter_val: ds.dataFilterVal };
  $('ds-exp-csv').onclick = () => safe(() => exportTableViaDialog('csv', ds.conn, ds.db, table, expOpts))();
  $('ds-exp-xlsx').onclick = () => safe(() => exportTableViaDialog('xlsx', ds.conn, ds.db, table, expOpts))();
  $('ds-open-query').onclick = () => qOpenWith(ds.conn, ds.db, `SELECT *\nFROM ${qidFor(table, ds.conn)}\nLIMIT ${limit} OFFSET ${ds.dataOffset};`).catch(fail);
}

async function dataView(targetId, table, stillHere, rerender) {
  const limit = ls.get('data.limit', 100);
  ds.dataCtx = { targetId, table, stillHere, rerender };
  $(targetId).innerHTML = `<div class="muted">${esc(L('Memuat data…', 'Loading rows…'))}</div>`;
  const inTxHere = ds.dataTx.active && ds.dataTx.conn === ds.conn && ds.dataTx.db === ds.db && ds.dataTx.table === table;
  let page;
  try {
    page = await api('table_data', {
      connId: ds.conn, dbName: ds.db, table, offset: ds.dataOffset, limit,
      sortCol: ds.dataSortCol, sortDir: ds.dataSortDir,
      filterCol: ds.dataFilterCol, filterOp: ds.dataFilterOp, filterVal: ds.dataFilterVal,
      txSession: inTxHere ? ds.dataTx.session : null,
    });
  } catch (e) { $(targetId).innerHTML = `<div class="callout err">${esc(e)}</div>`; return; }
  if (!stillHere() || !$(targetId)) return;
  ds.dataPage = page;
  dsPaintDataView();
}

/* ---------- Simpan ---------- */
async function dsSave() {
  document.activeElement?.blur?.();
  const d = ds.design;
  if (!d) return;
  if (!(await dsEnsureNoDataTx(ds.db))) return;
  const btn = $('ds-save');
  await busy(btn, async () => {
    const p = await api('designer_plan', { connId: ds.conn, dbName: ds.db, design: d });
    if (!p.statements.length) { toast(L('Tidak ada perubahan untuk disimpan.', 'No changes to save.')); return; }
    const icon = { danger: '⛔', warn: '⚠', info: 'ℹ' };
    const ok = await dialog({
      title: d.original ? L(`Simpan perubahan ${d.name}?`, `Save changes to ${d.name}?`) : L(`Buat tabel ${d.name}?`, `Create table ${d.name}?`),
      wide: true,
      body: `${p.warnings.length ? `<div class="issues" style="margin-bottom:10px">${p.warnings.map((w) => `<div class="issue ${w.level === 'danger' ? 'error' : w.level}" style="grid-template-columns:24px 1fr"><span>${icon[w.level]}</span><span>${esc(w.message)}</span></div>`).join('')}</div>` : ''}
        <p class="small muted">${dsPg() ? L(`SQL yang akan dijalankan di schema <b>${esc(ds.db)}</b> (satu transaksi, gagal = dibatalkan):`, `SQL to run on schema <b>${esc(ds.db)}</b> (single transaction, failure = rolled back):`) : L(`SQL yang akan dijalankan di <b>${esc(ds.db)}</b> (strict mode):`, `SQL to run on <b>${esc(ds.db)}</b> (strict mode):`)}</p>
        <pre>${esc(p.statements.join(';\n\n') + ';')}</pre>`,
      ack: p.needs_confirm ? L('Saya paham perubahan ini bisa menghapus/mengubah data dan sudah memiliki backup.', 'I understand these changes may drop or alter data and I have a backup.') : null,
      yes: d.original ? L('Jalankan perubahan', 'Apply changes') : L('Buat tabel', 'Create table'),
      danger: p.needs_confirm,
    });
    if (!ok) return;
    const r = await api('designer_apply', { connId: ds.conn, dbName: ds.db, design: d, expected: p.statements, confirm: p.needs_confirm });
    dropTableCache(ds.conn, ds.db);
    if (r.error) {
      await dialog({
        title: L('Perubahan gagal', 'Changes failed'), wide: true, hideNo: true, yes: tt('common.close', null, 'Tutup'),
        body: `<div class="callout err"><b>${esc(L('Error dari server:', 'Server error:'))}</b> ${esc(r.error)}</div>
          ${r.executed.length ? `<p class="small">${L(`<b>${r.executed.length} perintah sebelumnya SUDAH berlaku</b> (DDL tidak bisa di-rollback):`, `<b>${r.executed.length} preceding statement(s) already committed</b> (DDL cannot be rolled back):`)}</p><pre>${esc(r.executed.join(';\n\n'))}</pre>` : `<p class="small">${esc(L('Tidak ada perubahan yang berlaku — struktur & data tetap seperti semula.', 'No changes were applied — table schema and data remain unchanged.'))}</p>`}
          <p class="small"><b>${esc(L('Perintah yang gagal:', 'Failed statement:'))}</b></p><pre>${esc(r.failed_statement || '')}</pre>`,
      });
      if (r.executed.length && d.original) { await getTables(ds.conn, ds.db, true); dsRenderTables(); }
      if (r.executed.length) { const name = r.executed.some((s) => s.startsWith('RENAME TABLE') || / RENAME TO /.test(s)) ? d.name : d.original; if (name) { ds.design = null; await dsOpenTable(name); } }
      return;
    }
    toast(d.original ? L(`Perubahan ${d.name} tersimpan.`, `Saved changes to ${d.name}.`) : L(`Tabel ${d.name} dibuat.`, `Created table ${d.name}.`), 'ok');
    await getTables(ds.conn, ds.db, true);
    ds.design = null; ds.base = null; ds.table = null;
    await dsOpenTable(d.name);
  });
}

async function dsDropTableNamed(tableName) {
  if (!tableName || !ds.conn || !ds.db) return;
  if (ds.table === tableName && isDirty() && !(await dsConfirmDiscard())) return;
  if (!(await dsEnsureNoDataTx(ds.db))) return;
  const t = (cache.tables[ds.conn + '|' + ds.db] || []).find((x) => x.name === tableName);
  const ok = await dialog({
    title: L(`Hapus tabel ${tableName}?`, `Drop table ${tableName}?`),
    body: `<div class="callout err">${L(`⚠ Tabel <b>${esc(ds.db)}.${esc(tableName)}</b>${t ? ` (~${fmt(t.rows_estimate)} baris)` : ''} beserta seluruh datanya akan dihapus permanen.`, `⚠ Table <b>${esc(ds.db)}.${esc(tableName)}</b>${t ? ` (~${fmt(t.rows_estimate)} rows)` : ''} and all its rows will be permanently dropped.`)}</div>`,
    typeWord: tableName, yes: L('Hapus Tabel', 'Drop Table'), danger: true,
  });
  if (!ok) return;
  await api('drop_table', { connId: ds.conn, dbName: ds.db, table: tableName, confirm: tableName });
  toast(L(`Tabel ${tableName} dihapus.`, `Dropped table ${tableName}.`), 'ok');
  if (ds.table === tableName || ds.design?.original === tableName) {
    ds.design = null; ds.base = null; ds.table = null;
    dsEmptyEditor();
  }
  await getTables(ds.conn, ds.db, true);
  dsRenderTables();
}

async function dsDropTable() {
  if (ds.design?.original) return dsDropTableNamed(ds.design.original);
}

/* =====================================================================
   Editor SQL (pewarnaan sintaks, nomor baris, Tab, ⌘/ komentar)
   ===================================================================== */
const qid = (n) => '`' + String(n).replace(/`/g, '``') + '`';
const SQL_KW = new Set(`ADD ALL ALTER ALGORITHM AND AS ASC AUTO_INCREMENT BEGIN BETWEEN BIGINT BLOB BOOLEAN BY CALL CASE CHANGE CHAR CLOSE COLLATE COLUMN COMMENT COMMIT CONSTRAINT CONTAINS CONTINUE CREATE CROSS CURSOR DATA DATABASE DATE DATETIME DECIMAL DECLARE DEFAULT DEFINER DELETE DELIMITER DESC DESCRIBE DETERMINISTIC DISTINCT DO DOUBLE DROP DUPLICATE EACH ELSE ELSEIF END ENGINE ENUM EXISTS EXIT EXPLAIN FALSE FETCH FLOAT FOR FOREIGN FROM FULL FUNCTION GROUP HANDLER HAVING IF IGNORE IN INDEX INNER INOUT INSERT INT INTEGER INTERVAL INTO INVOKER IS ITERATE JOIN JSON KEY LEAVE LEFT LIKE LIMIT LONGTEXT LOOP MODIFIES NOT NULL OFFSET ON OPEN OR ORDER OUT OUTER OVER PARTITION PRIMARY PROCEDURE READS RECURSIVE REFERENCES REGEXP REPEAT REPLACE RETURN RETURNS RIGHT ROLLBACK ROW ROWS SECURITY SELECT SET SHOW SMALLINT SQL START TABLE TABLES TEXT THEN TIMESTAMP TINYINT TO TRANSACTION TRIGGER TRUE TRUNCATE UNION UNIQUE UNSIGNED UNTIL UPDATE USE USING VALUES VARCHAR VIEW WHEN WHERE WHILE WITH`.split(/\s+/));

function hlSql(src) {
  const re = /(--[^\n]*|#[^\n]*|\/\*[\s\S]*?(?:\*\/|$))|('(?:\\[\s\S]|''|[^'\\])*'?|"(?:\\[\s\S]|""|[^"\\])*"?)|(`[^`]*`?)|(\b\d+(?:\.\d+)?\b)|([A-Za-z_][A-Za-z0-9_$]*)(?=(\s*\())?|([\s\S])/g;
  let out = '', m;
  while ((m = re.exec(src))) {
    if (m[1]) out += `<span class="tk-com">${esc(m[1])}</span>`;
    else if (m[2]) out += `<span class="tk-str">${esc(m[2])}</span>`;
    else if (m[3]) out += `<span class="tk-id">${esc(m[3])}</span>`;
    else if (m[4]) out += `<span class="tk-num">${esc(m[4])}</span>`;
    else if (m[5]) {
      const u = m[5].toUpperCase();
      out += SQL_KW.has(u) ? `<span class="tk-kw">${esc(m[5])}</span>` : m[6] !== undefined ? `<span class="tk-fn">${esc(m[5])}</span>` : esc(m[5]);
    } else out += esc(m[7]);
  }
  return out;
}

function sqlEditor(host, { value = '', onChange = () => {}, onRun = null, onRunAll = null, onSave = null, height = 260, complete = null } = {}) {
  host.innerHTML = `<div class="sqled" style="--ed-h:${height}px"><div class="sqled-gutter"></div><div class="sqled-area"><pre class="sqled-hl" aria-hidden="true"></pre><textarea class="sqled-ta" spellcheck="false" autocapitalize="off" autocomplete="off" autocorrect="off" wrap="off"></textarea></div></div>`;
  const ta = host.querySelector('textarea'), hl = host.querySelector('.sqled-hl'), gut = host.querySelector('.sqled-gutter');
  let lines = -1, raf = 0;
  const sync = () => { hl.scrollTop = ta.scrollTop; hl.scrollLeft = ta.scrollLeft; gut.scrollTop = ta.scrollTop; };
  const paint = () => {
    hl.innerHTML = hlSql(ta.value) + '\n\n';
    const n = ta.value.split('\n').length;
    if (n !== lines) { lines = n; gut.textContent = Array.from({ length: n }, (_, i) => i + 1).join('\n') + '\n\n'; }
    sync();
  };
  const changed = () => { cancelAnimationFrame(raf); raf = requestAnimationFrame(paint); onChange(ta.value); };
  // Sisipkan teks lewat execCommand agar Undo (⌘Z) tetap berfungsi.
  const insert = (text) => { if (!document.execCommand('insertText', false, text)) { ta.setRangeText(text, ta.selectionStart, ta.selectionEnd, 'end'); } changed(); };
  // ---- Saran (autocomplete) ----
  let pop = null, ac = null, acTok = 0, acQuiet = false;
  const acClose = () => { acTok++; ac = null; if (pop) pop.hidden = true; };
  const caretXY = (idx) => {
    const v = ta.value, l0 = v.lastIndexOf('\n', idx - 1) + 1;
    const line = (v.slice(0, l0).match(/\n/g) || []).length;
    let col = 0;
    for (const ch of v.slice(l0, idx)) col = ch === '\t' ? col + 2 - (col % 2) : col + 1;
    const cs = getComputedStyle(ta), r = ta.getBoundingClientRect();
    const lh = parseFloat(cs.lineHeight) || 19;
    return { x: r.left + parseFloat(cs.paddingLeft) + col * monoCharW(cs) - ta.scrollLeft, y: r.top + parseFloat(cs.paddingTop) + line * lh - ta.scrollTop, lh };
  };
  const acSel = (n) => {
    if (!ac) return;
    const len = ac.items.length;
    ac.sel = ((n % len) + len) % len;
    $$('.ac-item', pop).forEach((el, i) => el.classList.toggle('active', i === ac.sel));
    pop.querySelector('.ac-item.active')?.scrollIntoView({ block: 'nearest' });
  };
  const acAccept = (it) => {
    if (!it || !ac) return;
    const start = ac.start, end = ta.selectionStart;
    acClose();
    ta.focus();
    ta.setSelectionRange(start, end);
    acQuiet = true;
    try { insert(it.insert); } finally { acQuiet = false; }
    if (it.back) { const p = ta.selectionStart - it.back; ta.setSelectionRange(p, p); }
  };
  const acRender = () => {
    if (!pop) {
      pop = document.createElement('div');
      pop.className = 'sqled-ac';
      pop.setAttribute('role', 'listbox');
      document.body.appendChild(pop);
      pop.addEventListener('mousedown', (e) => { e.preventDefault(); const it = e.target.closest('[data-i]'); if (it && ac) acAccept(ac.items[Number(it.dataset.i)]); });
    }
    const acKindMap = getAcKind();
    pop.innerHTML = ac.items.map((it, i) => `<div class="ac-item ${i === ac.sel ? 'active' : ''}" data-i="${i}" role="option"><span class="ac-k ac-${it.kind}">${AC_ICON[it.kind]}</span><span class="ac-l">${acMark(it.label, ac.prefix)}</span><span class="ac-d">${esc(it.detail || acKindMap[it.kind])}</span></div>`).join('')
      + `<div class="ac-foot">${esc(L('↵ / Tab pilih · ↑↓ pindah · Esc tutup', '↵ / Tab pick · ↑↓ move · Esc close'))}</div>`;
    pop.hidden = false;
    const { x, y, lh } = caretXY(ac.start);
    const ph = pop.offsetHeight, below = y + lh + 2;
    pop.style.top = Math.max(8, below + ph > window.innerHeight - 8 && y - ph - 2 > 8 ? y - ph - 2 : below) + 'px';
    pop.style.left = Math.max(8, Math.min(x - 30, window.innerWidth - pop.offsetWidth - 8)) + 'px';
  };
  const acUpdate = async (force) => {
    if (!complete || (!force && ls.get('ed.suggest', true) === false)) return acClose();
    const pos = ta.selectionStart;
    if (pos !== ta.selectionEnd) return acClose();
    const before = ta.value.slice(0, pos);
    const prefix = before.match(/[A-Za-z0-9_$]*$/)[0];
    if (/^\d/.test(prefix)) return acClose();
    const start = pos - prefix.length;
    const qm = before.slice(0, start).match(/(?:(`[^`]+`|[A-Za-z_][\w$]*)\.)?(`[^`]+`|[A-Za-z_][\w$]*)\.$/);
    if (!force && !prefix && !qm) return acClose();
    const tok = ++acTok;
    const unq = (s) => (s ? s.replace(/^`|`$/g, '') : null);
    let items;
    try { items = await complete({ text: ta.value, pos, start, prefix, qual: qm ? [unq(qm[1]), unq(qm[2])] : null }); } catch { items = []; }
    if (tok !== acTok || document.activeElement !== ta || ta.selectionStart !== pos) return;
    if (!items.length || (!force && items.length === 1 && items[0].insert.toLowerCase() === prefix.toLowerCase())) return acClose();
    ac = { items, sel: 0, start, prefix };
    acRender();
  };
  const acOnInput = (e) => {
    if (!complete || acQuiet) return;
    const d = e.inputType === 'insertText' ? e.data : null;
    if (d && d.length === 1 && /[A-Za-z0-9_$.]/.test(d)) acUpdate(false);   // ketik biasa, bukan tempel
    else if (ac && e.inputType === 'deleteContentBackward') acUpdate(false);
    else acClose();
  };
  // true = tombol sudah ditangani oleh popup saran
  const acKey = (e) => {
    if (complete && ((e.ctrlKey && e.code === 'Space') || (e.altKey && e.key === 'Escape'))) { e.preventDefault(); acUpdate(true); return true; }
    if (!ac) return false;
    const plain = !e.metaKey && !e.ctrlKey && !e.altKey && !e.shiftKey;
    if (plain && (e.key === 'ArrowDown' || e.key === 'ArrowUp')) { e.preventDefault(); acSel(ac.sel + (e.key === 'ArrowDown' ? 1 : -1)); return true; }
    if (plain && (e.key === 'PageDown' || e.key === 'PageUp')) { e.preventDefault(); acSel(Math.max(0, Math.min(ac.items.length - 1, ac.sel + (e.key === 'PageDown' ? 8 : -8)))); return true; }
    if (plain && (e.key === 'Enter' || e.key === 'Tab')) {
      const it = ac.items[ac.sel];
      if (e.key === 'Enter' && it.insert.toLowerCase() === ac.prefix.toLowerCase()) { acClose(); return false; }   // sudah lengkap: Enter = baris baru
      e.preventDefault();
      acAccept(it);
      return true;
    }
    if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); acClose(); return true; }
    if (isMod(e) || ['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(e.key)) acClose();
    return false;
  };
  ta.addEventListener('blur', acClose);
  ta.addEventListener('mousedown', acClose);
  ta.addEventListener('scroll', () => ac && acClose());
  document.addEventListener('scroll', (e) => { if (ac && e.target !== pop) acClose(); }, true);
  window.addEventListener('resize', () => ac && acClose());
  const lineBounds = () => {
    const v = ta.value, a = v.lastIndexOf('\n', ta.selectionStart - 1) + 1;
    let b = v.indexOf('\n', Math.max(ta.selectionEnd - (ta.selectionEnd > ta.selectionStart && v[ta.selectionEnd - 1] === '\n' ? 1 : 0), ta.selectionStart));
    if (b < 0) b = v.length;
    return [a, b];
  };
  const mapLines = (fn) => {
    const [a, b] = lineBounds();
    const block = ta.value.slice(a, b).split('\n');
    const out = fn(block).join('\n');
    ta.setSelectionRange(a, b);
    insert(out);
    ta.setSelectionRange(a, a + out.length);
  };
  const formatSqlInEditor = () => {
    if (typeof window.formatSql !== 'function') return false;
    const hasSel = ta.selectionStart !== ta.selectionEnd;
    const a = hasSel ? ta.selectionStart : 0;
    const b = hasSel ? ta.selectionEnd : ta.value.length;
    const src = ta.value.slice(a, b);
    if (!src.trim()) return false;
    const formatted = window.formatSql(src);
    if (formatted === src) return false;
    ta.focus();
    ta.setSelectionRange(a, b);
    insert(formatted);
    ta.setSelectionRange(a, a + formatted.length);
    return true;
  };
  ta.addEventListener('input', (e) => { changed(); acOnInput(e); });
  ta.addEventListener('scroll', sync);
  ta.addEventListener('keydown', (e) => {
    if (acKey(e)) return;
    if (isMod(e) && e.key === 'Enter') { e.preventDefault(); e.stopPropagation(); (e.shiftKey ? onRunAll : onRun)?.(); return; }
    if (isMod(e) && e.key.toLowerCase() === 's' && onSave) { e.preventDefault(); e.stopPropagation(); onSave(); return; }
    if (isMod(e) && e.shiftKey && !e.altKey && e.key.toLowerCase() === 'f') {
      e.preventDefault();
      e.stopPropagation();
      const did = formatSqlInEditor();
      toast(tt(did ? 'q.formatted' : 'q.format_noop', null, did ? 'SQL dirapikan.' : 'SQL sudah rapi.'), did ? 'ok' : '');
      return;
    }
    if (isMod(e) && e.key === '/') {
      e.preventDefault();
      mapLines((ls) => { const all = ls.filter((l) => l.trim()).every((l) => /^\s*-- ?/.test(l)); return ls.map((l) => (all ? l.replace(/^(\s*)-- ?/, '$1') : l.trim() ? '-- ' + l : l)); });
      return;
    }
    if (e.key === 'Tab') {
      e.preventDefault();
      if (e.shiftKey) mapLines((ls) => ls.map((l) => l.replace(/^ {1,2}/, '')));
      else if (ta.value.slice(ta.selectionStart, ta.selectionEnd).includes('\n')) mapLines((ls) => ls.map((l) => '  ' + l));
      else insert('  ');
      return;
    }
    if (e.key === 'Enter' && !isMod(e) && !e.shiftKey && !e.altKey) {
      const v = ta.value, a = v.lastIndexOf('\n', ta.selectionStart - 1) + 1;
      const indent = v.slice(a).match(/^[ \t]*/)[0];
      if (indent) { e.preventDefault(); insert('\n' + indent); }
    }
  });
  ta.value = value;
  paint();
  return {
    get value() { return ta.value; },
    set value(v) { ta.value = v; paint(); },
    selection: () => ta.value.slice(ta.selectionStart, ta.selectionEnd),
    format: formatSqlInEditor,
    focus: () => ta.focus(),
    closeSuggest: acClose,
    textarea: ta,
  };
}

/* ---------- Saran SQL (autocomplete) ---------- */
const SQL_FUNCS = `ABS AVG CAST CEIL CHAR_LENGTH COALESCE CONCAT CONCAT_WS CONVERT COUNT CURDATE CURRENT_TIMESTAMP CURTIME DATE DATEDIFF DATE_ADD DATE_FORMAT DATE_SUB DAY DAYNAME DENSE_RANK FIELD FIND_IN_SET FLOOR FORMAT FROM_UNIXTIME GREATEST GROUP_CONCAT HEX HOUR IF IFNULL INSTR JSON_ARRAY JSON_CONTAINS JSON_EXTRACT JSON_OBJECT JSON_UNQUOTE LAG LAST_DAY LAST_INSERT_ID LEAD LEAST LEFT LENGTH LOCATE LOWER LPAD LTRIM MAX MD5 MIN MINUTE MOD MONTH MONTHNAME NOW NULLIF RAND RANK REGEXP_REPLACE REPLACE REVERSE RIGHT ROUND ROW_NUMBER RPAD RTRIM SHA2 SIGN SUBSTRING SUBSTRING_INDEX SUM STR_TO_DATE TIMESTAMPDIFF TIME_FORMAT TRIM TRUNCATE UNIX_TIMESTAMP UPPER UUID WEEK YEAR`.split(/\s+/);
const SQL_PHRASES = ['ORDER BY', 'GROUP BY', 'LEFT JOIN', 'INNER JOIN', 'RIGHT JOIN', 'CROSS JOIN', 'INSERT INTO', 'DELETE FROM', 'IS NULL', 'IS NOT NULL', 'NOT NULL', 'NOT IN', 'NOT EXISTS', 'UNION ALL', 'PRIMARY KEY', 'FOREIGN KEY', 'ON DUPLICATE KEY UPDATE', 'CREATE TABLE', 'ALTER TABLE', 'DROP TABLE', 'SHOW TABLES', 'SHOW CREATE TABLE', 'SHOW COLUMNS FROM', 'SELECT * FROM', 'SELECT COUNT(*) FROM'];
const getAcKind = () => ({ kw: L('kata kunci', 'keyword'), fn: L('fungsi', 'function'), db: 'database', tbl: L('tabel', 'table'), view: 'view', col: L('kolom', 'column'), alias: 'alias' });
const AC_ICON = { kw: 'K', fn: 'ƒ', db: 'D', tbl: 'T', view: 'V', col: 'C', alias: 'A' };
const AC_NOT_ALIAS = new Set('WHERE ON USING JOIN LEFT RIGHT INNER OUTER CROSS NATURAL STRAIGHT_JOIN SET VALUES VALUE SELECT GROUP ORDER LIMIT HAVING UNION FOR LOCK PARTITION USE FORCE IGNORE WINDOW RETURNING INTO FROM'.split(' '));
const AC_ID = '(`(?:[^`]|``)+`|[A-Za-z_][A-Za-z0-9_$]*)';
const AC_REF = new RegExp(`\\s*${AC_ID}(?:\\s*\\.\\s*${AC_ID})?(?:\\s+(?:AS\\s+)?${AC_ID})?`, 'iy');
const SQL_SKIP = /--[^\n]*|#[^\n]*|\/\*[\s\S]*?(?:\*\/|$)|'(?:\\[\s\S]|''|[^'\\])*'?|"(?:\\[\s\S]|""|[^"\\])*"?|`[^`]*`?|;/g;

const _charW = {};
function monoCharW(cs) {
  const font = `${cs.fontWeight} ${cs.fontSize} ${cs.fontFamily}`;
  if (!_charW[font]) { const c = document.createElement('canvas').getContext('2d'); c.font = font; _charW[font] = c.measureText('M'.repeat(20)).width / 20; }
  return _charW[font];
}
function acMark(label, prefix) {
  const i = prefix ? label.toLowerCase().indexOf(prefix.toLowerCase()) : -1;
  return i < 0 ? esc(label) : esc(label.slice(0, i)) + '<b>' + esc(label.slice(i, i + prefix.length)) + '</b>' + esc(label.slice(i + prefix.length));
}
const sqlIdent = (n) => (/^[A-Za-z_][A-Za-z0-9_$]*$/.test(n) && !SQL_KW.has(n.toUpperCase()) ? n : '`' + n.replace(/`/g, '``') + '`');
const unqIdent = (x) => (x && x[0] === '`' ? x.slice(1, -1).replace(/``/g, '`') : x);

function getCols(connId, dbName, table) {
  const k = `${connId}|${dbName}|${table}`;
  if (!cache.cols[k]) cache.cols[k] = api('list_columns', { connId, dbName, table }).catch(() => { delete cache.cols[k]; return []; });
  return cache.cols[k];
}
/* Buang cache metadata (mis. setelah DDL) agar saran memakai struktur terbaru. dbName null = seluruh koneksi. */
function sqlCacheDrop(connId, dbName = null, { keepObjs = false } = {}) {
  const pre = connId + '|' + (dbName != null ? dbName + '|' : '');
  for (const store of keepObjs ? [cache.cols, cache.tables] : [cache.cols, cache.tables, cache.objs]) for (const k of Object.keys(store || {})) if ((k + '|').startsWith(pre)) delete store[k];
  if (dbName == null) delete cache.dbs[connId];
}

/* Statement tempat kursor berada: apakah kursor di dalam komentar/string, dan teks statement dengan komentar & string dikosongkan. */
function sqlContext(text, pos) {
  let s = 0, e = text.length, eSet = false, inside = false, m;
  const re = new RegExp(SQL_SKIP.source, 'g');
  while ((m = re.exec(text))) {
    const a = m.index, tk = m[0], b = a + tk.length;
    if (tk === ';') { if (b <= pos) s = b; else if (!eSet) { e = a; eSet = true; } continue; }
    if (a >= pos) { if (eSet) break; continue; }
    const open = tk[0] === '-' || tk[0] === '#' || (tk[0] === '/' ? !tk.endsWith('*/') || tk.length < 4 : tk.length < 2 || tk[tk.length - 1] !== tk[0]);
    if (pos < b || (pos === b && open)) inside = true;
  }
  const clean = text.slice(s, e).replace(new RegExp(SQL_SKIP.source.replace(/\|;$/, ''), 'g'), (t) => (t[0] === '`' ? t : ' '.repeat(t.length)));
  return { inside, start: s, clean };
}

/* Tabel yang dirujuk statement (FROM/JOIN/UPDATE/INTO/TABLE) beserta alias-nya. */
function sqlRefs(clean) {
  const refs = [], kre = /\b(FROM|JOIN|UPDATE|INTO|TABLE|DESCRIBE)\b/gi;
  let k;
  while ((k = kre.exec(clean)) && refs.length < 8) {
    let at = kre.lastIndex;
    for (;;) {
      AC_REF.lastIndex = at;
      const m = AC_REF.exec(clean);
      if (!m || (!m[2] && m[1][0] !== '`' && SQL_KW.has(m[1].toUpperCase()))) break;
      const al = unqIdent(m[3]);
      refs.push({ db: m[2] ? unqIdent(m[1]) : null, table: unqIdent(m[2] || m[1]), alias: al && !SQL_KW.has(al.toUpperCase()) && !AC_NOT_ALIAS.has(al.toUpperCase()) ? al : null });
      const comma = /\s*,/y;
      comma.lastIndex = AC_REF.lastIndex;
      if (!/^(FROM|UPDATE)$/i.test(k[1]) || !comma.test(clean)) break;
      at = comma.lastIndex;
    }
  }
  return refs;
}

function acRank(items, prefix, limit = 60) {
  const p = prefix.toLowerCase(), seen = new Set(), out = [];
  for (const it of items) {
    const m = (it.match ?? it.label).toLowerCase();
    let score;
    if (!p) score = 1;
    else if (m === p) score = 0;
    else if (m.startsWith(p)) score = 1;
    else if (m.includes('_' + p) || m.includes(' ' + p)) score = 2;
    else if (p.length >= 2 && m.includes(p)) score = 3;
    else continue;
    const key = it.kind + '|' + it.insert.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    out.push({ ...it, score });
  }
  out.sort((a, b) => a.score - b.score || a.rank - b.rank || (p ? a.label.length - b.label.length : 0) || a.idx - b.idx);
  return out.slice(0, limit);
}

/* Penyedia saran untuk sqlEditor: kata kunci, fungsi, database, tabel/view, kolom (sesuai tabel di statement), alias. */
async function sqlComplete(connId, db, { text, pos, start, prefix, qual }) {
  const cx = sqlContext(text, pos);
  if (cx.inside) return [];
  const items = [], L = (s) => (s || '').toLowerCase();
  const push = (label, kind, rank, o = {}) => items.push({ label, kind, rank, insert: o.insert ?? label, detail: o.detail, back: o.back || 0, match: o.match, idx: items.length });
  const tablesOf = (d) => (connId && d ? getTables(connId, d).catch(() => []) : Promise.resolve([]));
  const colsOf = async (ref) => {
    const d = ref.db || db, t = (await tablesOf(d)).find((x) => L(x.name) === L(ref.table));
    return t ? (await getCols(connId, d, t.name)).map((c) => ({ ...c, tbl: t.name })) : [];
  };
  const pushTables = (list, rank) => list.forEach((t) => push(t.name, t.table_type === 'VIEW' ? 'view' : 'tbl', rank, { insert: sqlIdent(t.name), detail: t.table_type === 'VIEW' ? 'view' : L(`tabel · ~${fmt(t.rows_estimate)} baris`, `table · ~${fmt(t.rows_estimate)} rows`) }));
  // Kata yang sedang diketik jangan dibaca sebagai nama tabel/alias.
  const a = start - cx.start, b = pos - cx.start;
  const refs = sqlRefs(cx.clean.slice(0, a) + ' '.repeat(b - a) + cx.clean.slice(b));

  if (qual) {   // alias.kolom, tabel.kolom, db.tabel(.kolom)
    const [q1, q2] = qual;
    const ref = (!q1 && refs.find((r) => r.alias && L(r.alias) === L(q2))) || refs.find((r) => L(r.table) === L(q2) && (!q1 || L(r.db || db) === L(q1))) || { db: q1, table: q2 };
    const cols = await colsOf(ref);
    cols.forEach((c) => push(c.name, 'col', 0, { insert: sqlIdent(c.name), detail: c.col_type }));
    if (!cols.length && !q1 && connId) {
      const d = (await getDbs(connId).catch(() => [])).find((x) => L(x) === L(q2));
      if (d) pushTables(await tablesOf(d), 0);
    }
    return acRank(items, prefix);
  }

  const head = cx.clean.slice(0, start - cx.start).replace(/\s+$/, '');
  const prev = (head.match(/([A-Za-z_]+)$/) || [])[1]?.toUpperCase() || '';
  const clauses = head.match(/\b(SELECT|FROM|JOIN|WHERE|SET|ON|USING|GROUP|ORDER|HAVING|LIMIT|INTO|VALUES|UPDATE)\b/gi) || [];
  const clause = (clauses[clauses.length - 1] || '').toUpperCase();
  const kwCase = (s) => (prefix && prefix === prefix.toLowerCase() ? s.toLowerCase() : s);
  const dbs = () => (connId ? getDbs(connId).catch(() => []) : Promise.resolve([]));

  if (prev === 'USE' || prev === 'DATABASE') {
    (await dbs()).forEach((d) => push(d, 'db', 0, { insert: sqlIdent(d) }));
  } else if (['FROM', 'JOIN', 'UPDATE', 'INTO', 'TABLE', 'DESCRIBE', 'TRUNCATE'].includes(prev) || (head.endsWith(',') && clause === 'FROM')) {
    pushTables(await tablesOf(db), 0);
    (await dbs()).forEach((d) => push(d, 'db', 1, { insert: sqlIdent(d) }));
  } else {
    const lists = await Promise.all(refs.map(colsOf));
    const count = {};
    lists.flat().forEach((c) => { count[L(c.name)] = (count[L(c.name)] || 0) + 1; });
    refs.forEach((r, i) => lists[i].forEach((c) => {
      const q = r.alias || r.table, amb = count[L(c.name)] > 1;   // nama kolom ganda → beri awalan alias/tabel
      push(amb ? `${q}.${c.name}` : c.name, 'col', 0, { insert: amb ? `${sqlIdent(q)}.${sqlIdent(c.name)}` : sqlIdent(c.name), match: c.name, detail: `${c.tbl} · ${c.col_type}` });
    }));
    refs.forEach((r) => r.alias && push(r.alias, 'alias', 1, { insert: r.alias, detail: r.table }));
    SQL_PHRASES.forEach((k) => push(kwCase(k), 'kw', 2));
    SQL_KW.forEach((k) => push(kwCase(k), 'kw', 2));
    SQL_FUNCS.forEach((f) => push(kwCase(f) + '()', 'fn', 3, { insert: kwCase(f) + '()', back: 1, match: f }));
    if (prefix) pushTables(await tablesOf(db), 4);
  }
  return acRank(items, prefix);
}

/* =====================================================================
   Designer: View, Fungsi, Prosedur
   ===================================================================== */
cache.objs = {};
const getKindLabel = (k) => ({ TABLE: L('Tabel', 'Table'), VIEW: 'View', FUNCTION: L('Fungsi', 'Function'), PROCEDURE: L('Prosedur', 'Procedure') }[k] || k);
const KIND_SHORT = { TABLE: 'Tabel', VIEW: 'View', FUNCTION: 'Fungsi', PROCEDURE: 'Proc' };   /* segmen explorer: muat dalam satu baris */
const OBJ_TEMPLATE = {
  VIEW: (t) => `CREATE VIEW \`v_baru\` AS\nSELECT\n  *\nFROM ${qid(t || 'nama_tabel')}`,
  FUNCTION: () => 'CREATE FUNCTION `fn_baru`(p_nilai INT)\nRETURNS INT\nDETERMINISTIC\nBEGIN\n  -- tulis logika di sini\n  RETURN p_nilai * 2;\nEND',
  PROCEDURE: () => 'CREATE PROCEDURE `sp_baru`(IN p_id INT)\nBEGIN\n  -- tulis logika di sini\n  SELECT p_id;\nEND',
};
/* PostgreSQL: badan fungsi di antara $$ … $$ (plpgsql). Nama tanpa schema → dibuat di schema terpilih. */
const OBJ_TEMPLATE_PG = {
  VIEW: (t) => `CREATE VIEW v_baru AS\nSELECT\n  *\nFROM ${t ? '"' + t.replace(/"/g, '""') + '"' : 'nama_tabel'}`,
  FUNCTION: () => 'CREATE FUNCTION fn_baru(p_nilai integer)\nRETURNS integer\nLANGUAGE plpgsql\nAS $$\nBEGIN\n  -- tulis logika di sini\n  RETURN p_nilai * 2;\nEND;\n$$',
  PROCEDURE: () => "CREATE PROCEDURE sp_baru(p_id integer)\nLANGUAGE plpgsql\nAS $$\nBEGIN\n  -- tulis logika di sini\n  RAISE NOTICE 'id = %', p_id;\nEND;\n$$",
};

async function getObjs(connId, dbName, force = false) {
  if (!connId || !dbName) return [];
  const k = connId + '|' + dbName;
  if (force || !cache.objs[k]) cache.objs[k] = await api('objects_list', { connId, dbName });
  return cache.objs[k];
}

function dsKindCounts() {
  const tables = (cache.tables[ds.conn + '|' + ds.db] || []).filter((t) => t.table_type === 'BASE TABLE').length;
  const objs = cache.objs[ds.conn + '|' + ds.db] || [];
  const n = { TABLE: tables, VIEW: 0, FUNCTION: 0, PROCEDURE: 0 };
  objs.forEach((o) => n[o.kind]++);
  const labelFor = (k) => tt({
    TABLE: 'exp.tab_table', VIEW: 'exp.tab_view', FUNCTION: 'exp.tab_func', PROCEDURE: 'exp.tab_proc',
  }[k], null, KIND_SHORT[k]);
  $$('#ds-kind .seg-btn').forEach((b) => {
    const lbl = labelFor(b.dataset.kind);
    b.classList.toggle('active', b.dataset.kind === ds.kind);
    b.innerHTML = `${esc(lbl)}<span class="cnt">${n[b.dataset.kind]}</span>`;
  });
  const activeLbl = labelFor(ds.kind);
  $('ds-new-table').textContent = tt('exp.new_kind', { kind: activeLbl }, '+ ' + activeLbl);
  $('ds-new-table').title = activeLbl;
  $('ds-table-filter').placeholder = tt('exp.search_kind', { kind: activeLbl.toLowerCase() }, `Cari ${activeLbl.toLowerCase()}…`);
}

function dsSetKind(kind) {
  ds.kind = kind;
  $('ds-table-filter').value = '';
  dsRenderTables();
}
$('ds-kind').addEventListener('click', (e) => { const b = e.target.closest('.seg-btn'); if (b) dsSetKind(b.dataset.kind); });

function dsRenderObjects() {
  const qv = $('ds-table-filter').value.toLowerCase();
  const list = (cache.objs[ds.conn + '|' + ds.db] || []).filter((o) => o.kind === ds.kind && (!qv || o.name.toLowerCase().includes(qv)));
  const icon = { VIEW: '◫', FUNCTION: 'ƒ', PROCEDURE: '⚙' }[ds.kind];
  const cur = ds.obj && ds.obj.kind === ds.kind ? ds.obj.original : null;
  const mysql = hasDesigner(connById(ds.conn));
  $('ds-tables').innerHTML = list.length ? list.map((o) => `
    <div class="item ${o.name === cur ? 'active' : ''}" data-obj="${esc(o.name)}" data-kind="${o.kind}" title="${esc([o.detail, o.definer && 'DEFINER ' + o.definer, o.comment].filter(Boolean).join(' · '))}">
      <span>${icon}</span><div class="grow"><div class="t">${esc(o.name)}</div></div>
    </div>`).join('') : `<div class="empty">${esc(L(`Belum ada ${getKindLabel(ds.kind).toLowerCase()}.`, `No ${getKindLabel(ds.kind).toLowerCase()}s yet.`))}${mysql ? `<br>${esc(L('Klik', 'Click'))} <b>+ ${esc(getKindLabel(ds.kind))}</b>.` : ''}</div>`;
}

async function dsOpenObject(kind, name) {
  if (!(await dsShow())) return;
  if (ds.obj && ds.obj.original === name && ds.obj.kind === kind) return;
  if (!(await dsConfirmDiscard())) return;
  $('ds-editor').innerHTML = `<div class="card muted">${esc(L('Memuat definisi…', 'Loading definition…'))}</div>`;
  const sql = await api('object_ddl', { connId: ds.conn, dbName: ds.db, kind, name });
  const info = (cache.objs[ds.conn + '|' + ds.db] || []).find((o) => o.kind === kind && o.name === name);
  const ro = !hasDesigner(connById(ds.conn));
  ds.design = null; ds.roTable = null; ds.base = null; ds.table = null; ds.dataOffset = 0;
  ds.obj = { kind, original: name, sql, base: sql, strip: false, info, tab: ro ? 'data' : 'def', ro };
  dsRenderTables();
  dsRenderObj();
}

async function dsNewObject(kind) {
  if (!(await dsConfirmDiscard())) return;
  const firstTable = (cache.tables[ds.conn + '|' + ds.db] || []).find((t) => t.table_type === 'BASE TABLE')?.name;
  const sql = (dsPg() ? OBJ_TEMPLATE_PG : OBJ_TEMPLATE)[kind](firstTable);
  ds.design = null; ds.roTable = null; ds.base = null; ds.table = null;
  ds.obj = { kind, original: '', sql, base: null, strip: false, info: null, tab: 'def', ro: false };
  dsRenderTables();
  dsRenderObj();
}

function dsRenderObj() {
  const o = ds.obj, isNew = !o.original;
  const i = o.info;
  const ro = !!o.ro;
  const pgo = dsPg();
  $('ds-editor').innerHTML = `
    <div class="card">
      <div class="ds-toolbar">
        <span class="badge acc">${esc(getKindLabel(o.kind).toUpperCase())}</span>
        <b class="mono">${esc(o.original || L('baru', 'new'))}</b>
        ${isNew ? `<span class="badge ok">${esc(L('BARU', 'NEW'))}</span>` : ''}
        ${ro ? `<span class="badge">${esc(tt('conn.ro_badge', null, 'HANYA BACA'))}</span>` : ''}
        <span class="dirty-dot" id="ds-dirty"></span>
        <span class="spacer"></span>
        ${ro || pgo ? '' : `<label class="check small" title="${esc(L('Hapus klausa DEFINER=… sehingga objek dimiliki user koneksi Anda. Centang bila muncul error hak akses (SUPER/SET USER).', 'Strip DEFINER=… clause so the current user owns the object. Check this if you get privilege errors (SUPER/SET USER).'))}"><input type="checkbox" id="obj-strip" ${o.strip ? 'checked' : ''}> ${esc(L('Hapus DEFINER', 'Strip DEFINER'))}</label>`}
        ${isNew ? '' : `<button class="btn ghost" id="obj-query" title="${esc(L('Buka pemanggilan objek ini di SQL Query', 'Open call statement in SQL Query'))}">⌨ Query</button>${ro ? '' : `<button class="btn danger ghost" id="obj-drop">${esc(tt('common.delete', null, 'Hapus'))}</button>`}`}
        ${ro ? '' : `<button class="btn primary" id="obj-save">${esc(isNew ? L('Buat', 'Create') : tt('common.save', null, 'Simpan'))} <kbd>${esc(K('⌘S'))}</kbd></button>`}
      </div>
      ${i ? `<div class="obj-meta">${i.detail ? `<span>${esc(i.detail)}</span>` : ''}${i.definer ? `<span>${pgo ? 'Owner' : 'DEFINER'} ${esc(i.definer)}</span>` : ''}${i.modified ? `<span>${esc(L('Diubah', 'Modified'))} ${esc(i.modified)}</span>` : ''}${i.comment ? `<span>${esc(i.comment)}</span>` : ''}</div>` : ''}
      ${!isNew ? `<div class="tabs"><button class="tab ${o.tab === 'def' ? 'active' : ''}" data-otab="def">${esc(L('Definisi', 'Definition'))}</button>${o.kind === 'VIEW'
        ? `<button class="tab ${o.tab === 'data' ? 'active' : ''}" data-otab="data">Data</button>`
        : `<button class="tab ${o.tab === 'run' ? 'active' : ''}" data-otab="run" id="obj-tab-run">${esc(L('▶ Jalankan', '▶ Run'))}</button>`}</div>` : ''}
      <div id="obj-body"></div>
      <div id="obj-msg"></div>
      ${o.tab === 'def' && !ro && pgo ? `<p class="hint" style="margin-top:8px">${L(`Tulis tepat satu <code>CREATE ${o.kind === 'VIEW' ? 'VIEW / MATERIALIZED VIEW' : o.kind} …</code>. Disimpan dalam <b>satu transaksi</b> dengan <code>CREATE OR REPLACE</code>; bila kolom view atau tipe kembalian berubah, objek dibuat ulang (DROP + CREATE) dengan komentar, hak akses, dan owner dibawa. Bila gagal atau menimpa objek lain, tidak ada yang berubah.`, `Write exactly one <code>CREATE ${o.kind === 'VIEW' ? 'VIEW / MATERIALIZED VIEW' : o.kind} …</code>. Saved in <b>one transaction</b> using <code>CREATE OR REPLACE</code>; if view columns or the return type change, the object is recreated (DROP + CREATE) keeping its comment, privileges and owner. If it fails or would overwrite another object, nothing changes.`)}</p>` : ''}
      ${o.tab === 'def' && !ro && !pgo ? `<p class="hint" style="margin-top:8px">${L(`Tulis definisi lengkap <code>CREATE ${o.kind} …</code> — tanpa DELIMITER. Disimpan dengan <code>CREATE OR REPLACE</code>: bila definisi salah, objek lama tetap utuh.`, `Write the full <code>CREATE ${o.kind} …</code> statement — without DELIMITER. Saved via <code>CREATE OR REPLACE</code> so existing objects stay safe on syntax errors.`)}</p>` : ''}
    </div>`;
  $$('[data-otab]', $('ds-editor')).forEach((b) => b.onclick = () => { o.tab = b.dataset.otab; dsRenderObj(); });
  if (!ro && !pgo) {
    $('obj-strip').onchange = (e) => { o.strip = e.target.checked; };
  }
  if (!ro) $('obj-save').onclick = () => dsObjSave();
  if (!isNew) {
    if (!ro) $('obj-drop').onclick = () => dsObjDrop().catch(fail);
    $('obj-query').onclick = () => {
      const qn = qidFor(pgo && o.kind !== 'VIEW' ? objBareName(o.original) : o.original, ds.conn);
      const call = { VIEW: `SELECT *\nFROM ${qn}\nLIMIT 100;`, FUNCTION: `SELECT ${pgo ? '* FROM ' : ''}${qn}(/* ${L('argumen', 'args')} */);`, PROCEDURE: `CALL ${qn}(/* ${L('argumen', 'args')} */);` }[o.kind];
      qOpenWith(ds.conn, ds.db, call).catch(fail);
    };
  }
  if (o.tab === 'data') { dataView('obj-body', o.original, () => ds.obj === o && o.tab === 'data', () => dsRenderObj()); }
  else if (o.tab === 'run') { rtRender(o).catch((e) => { if ($('obj-body')) $('obj-body').innerHTML = `<div class="callout err">${esc(e)}</div>`; }); }
  else if (ro) {
    $('obj-body').innerHTML = `<div class="pre-wrap"><pre id="obj-ro-ddl">${esc(o.sql)}</pre><button class="btn small copy" id="obj-ro-copy">${esc(tt('common.copy', null, 'Salin'))}</button></div>`;
    $('obj-ro-copy')?.addEventListener('click', () => copyText($('obj-ro-ddl').textContent, L('SQL disalin.', 'SQL copied.')));
  } else {
    const ed = sqlEditor($('obj-body'), { value: o.sql, height: 420, onChange: (v) => { o.sql = v; dsDirty(); }, onSave: () => dsObjSave(), complete: (cx) => sqlComplete(ds.conn, ds.db, cx) });
    if (isNew) setTimeout(() => ed.focus(), 30);
  }
  dsDirty();
}

async function dsObjSave() {
  const o = ds.obj;
  if (!o) return;
  if (o.original && !isDirty() && !o.strip) return toast(L('Tidak ada perubahan untuk disimpan.', 'No changes to save.'));
  const btn = $('obj-save');
  btn.disabled = true; btn.classList.add('busy');
  $('obj-msg').innerHTML = '';
  try {
    const r = await api('object_save', { spec: { conn_id: ds.conn, db: ds.db, kind: o.kind, original: o.original || '', sql: o.sql, strip_definer: o.strip } });
    toast(r.message, 'ok');
    await getObjs(ds.conn, ds.db, true);
    if (o.kind === 'VIEW') await getTables(ds.conn, ds.db, true);
    ds.obj = null;
    await dsOpenObject(o.kind, r.name);
  } catch (e) {
    $('obj-msg').innerHTML = `<div class="callout err" style="white-space:pre-wrap"><b>${esc(L('Tidak disimpan.', 'Not saved.'))}</b> ${esc(e)}${!dsPg() && /DEFINER|SUPER|SET USER|denied/i.test(String(e)) ? L('\n\nTips: centang "Hapus DEFINER" lalu simpan lagi.', '\n\nTip: check "Strip DEFINER" and save again.') : ''}</div>`;
  } finally { if (btn.isConnected) { btn.disabled = false; btn.classList.remove('busy'); } }
}

/* ---------- Jalankan & pratinjau function / procedure ---------- */
const RT_SESSION = 'rt-' + Math.random().toString(36).slice(2);

/* Tabel hasil hanya-baca (dipakai runner routine). */
function roTable(columns, rows) {
  const num = numericCols(columns, rows);
  return `<div class="table-wrap data"><table class="data-table">
    <thead><tr><th class="rn">#</th>${columns.map((c, i) => `<th class="${num[i] ? 'num' : ''}">${esc(c)}</th>`).join('')}</tr></thead>
    <tbody>${rows.map((r, i) => `<tr><td class="rn">${i + 1}</td>${r.map((v, c) => dataCell(v, num[c])).join('')}</tr>`).join('') || `<tr><td colspan="${columns.length + 1}" class="muted">${esc(L('0 baris.', '0 rows.'))}</td></tr>`}</tbody>
  </table></div>`;
}

async function rtRender(o) {
  const body = $('obj-body');
  if (!o.params) {
    body.innerHTML = `<div class="muted">${esc(L('Memuat parameter…', 'Loading parameters…'))}</div>`;
    o.params = await api('routine_params', { connId: ds.conn, dbName: ds.db, kind: o.kind, name: o.original });
    o.args = o.params.map(() => ({ v: '', isNull: false }));
    o.rtMode = o.rtMode || 'read';
    if (ds.obj !== o || o.tab !== 'run') return;
  }
  const inputs = o.params.map((p, i) => {
    const a = o.args[i], out = p.mode === 'OUT';
    return `<tr>
      <td><span class="badge ${p.mode === 'IN' ? '' : 'info'}">${p.mode}</span></td>
      <td class="mono">${esc(p.name)}</td>
      <td class="mono muted small">${esc(p.dtype)}</td>
      <td>${out ? `<span class="muted small">${esc(L('(keluaran — ditampilkan setelah dijalankan)', '(output — shown after running)'))}</span>`
        : `<input type="text" class="mono" data-rt-arg="${i}" value="${esc(a.v)}" ${a.isNull ? 'disabled' : ''} placeholder="${esc(L('nilai', 'value'))}" style="width:100%">`}</td>
      <td>${out ? '' : `<label class="check small"><input type="checkbox" data-rt-null="${i}" ${a.isNull ? 'checked' : ''}> NULL</label>`}</td>
    </tr>`;
  }).join('');
  body.innerHTML = `
    ${isDirty() ? `<div class="callout warn">${esc(L('Definisi diubah tetapi belum disimpan — yang dijalankan adalah versi yang tersimpan di server.', 'Definition has unsaved edits — the saved server version will run.'))}</div>` : ''}
    ${o.params.length ? `<div class="table-wrap"><table>
      <thead><tr><th>Mode</th><th>Parameter</th><th>${esc(L('Tipe', 'Type'))}</th><th>${esc(L('Nilai', 'Value'))}</th><th></th></tr></thead>
      <tbody>${inputs}</tbody></table></div>
      <p class="hint">${L('Nilai dikirim sebagai literal (teks/angka/tanggal seperti <code>2024-01-31</code>), bukan ekspresi SQL.', 'Values are passed as literals (text/numbers/dates like <code>2024-01-31</code>), not SQL expressions.')}</p>`
      : `<p class="muted">${esc(L(`${getKindLabel(o.kind)} ini tidak memiliki parameter.`, `This ${getKindLabel(o.kind).toLowerCase()} takes no parameters.`))}</p>`}
    <div class="data-bar">
      <label class="inline-label small">Mode
        <select id="rt-mode" class="slim-select">
          <option value="read" ${o.rtMode === 'read' ? 'selected' : ''}>${esc(L('🔒 Baca saja (aman, di-ROLLBACK)', '🔒 Read-only (safe, ROLLED BACK)'))}</option>
          <option value="auto" ${o.rtMode === 'auto' ? 'selected' : ''}>${esc(L('⚡ Auto-commit (perubahan permanen)', '⚡ Auto-commit (permanent changes)'))}</option>
        </select></label>
      <label class="inline-label small muted">${esc(L('maks baris', 'max rows'))}
        <select id="rt-max" class="slim-select">${[100, 1000, 5000].map((n) => `<option ${n === (o.rtMax || 1000) ? 'selected' : ''}>${n}</option>`).join('')}</select></label>
      <span class="spacer"></span>
      <button class="btn small ghost" id="rt-cancel" hidden>■ ${esc(L('Hentikan', 'Stop'))}</button>
      <button class="btn primary" id="rt-run">${esc(tt('q.run', null, '▶ Jalankan'))} <kbd>${esc(K('⌘↵'))}</kbd></button>
    </div>
    <div id="rt-out"></div>`;
  $$('[data-rt-arg]', body).forEach((el) => el.oninput = () => { o.args[el.dataset.rtArg].v = el.value; });
  $$('[data-rt-null]', body).forEach((el) => el.onchange = () => { o.args[el.dataset.rtNull].isNull = el.checked; rtRender(o); });
  $('rt-mode').onchange = (e) => { o.rtMode = e.target.value; };
  $('rt-max').onchange = (e) => { o.rtMax = Number(e.target.value); };
  $('rt-run').onclick = () => rtRun(o);
  $('rt-cancel').onclick = () => { T.core.invoke('query_cancel', { session: RT_SESSION }); toast(L('Menghentikan di server…', 'Canceling on server…')); };
  if (o.rtOut) rtPaintOut(o);
}

async function rtRun(o) {
  if (o.rtRunning) return;
  const spec = { session: RT_SESSION, conn_id: ds.conn, db: ds.db, kind: o.kind, name: o.original,
    args: o.params.map((p, i) => (p.mode === 'OUT' || o.args[i].isNull ? null : o.args[i].v)),
    mode: o.rtMode, max_rows: o.rtMax || 1000, confirmed: false };
  const setBusy = (on) => {
    o.rtRunning = on;
    const b = $('rt-run'), c = $('rt-cancel');
    if (b) { b.disabled = on; b.classList.toggle('busy', on); }
    if (c) c.hidden = !on;
  };
  setBusy(true);
  try {
    let r = await api('routine_run', { spec });
    if (r.needs_confirm) {
      setBusy(false);
      const ok = await dialog({
        title: L(`Jalankan ${getKindLabel(o.kind).toLowerCase()} ${o.original} dengan auto-commit?`, `Run ${getKindLabel(o.kind).toLowerCase()} ${o.original} with auto-commit?`), wide: true,
        body: `<div class="callout err">${L('⚡ Mode <b>Auto-commit</b>: semua perubahan yang dilakukan routine ini <b>langsung permanen</b> dan tidak bisa dibatalkan.', '⚡ <b>Auto-commit</b> mode: any data modified by this routine is <b>committed immediately</b> and cannot be rolled back.')}</div><pre>${esc(r.sql)}</pre>`,
        ack: L('Saya sudah memeriksa routine ini dan memahami akibatnya.', 'I have reviewed this routine and understand its effects.'), yes: L('Jalankan', 'Run'), danger: true,
      });
      if (!ok) return;
      spec.confirmed = true;
      setBusy(true);
      r = await api('routine_run', { spec });
    }
    o.rtOut = { r, set: 0 };
  } catch (e) {
    o.rtOut = { error: String(e) };
  } finally {
    setBusy(false);
    if (ds.obj === o && o.tab === 'run' && $('rt-out')) rtPaintOut(o);
  }
}

function rtPaintOut(o) {
  const box = $('rt-out'), out = o.rtOut;
  if (!box || !out) return;
  if (out.error) { box.innerHTML = `<div class="callout err" style="white-space:pre-wrap">${esc(out.error)}</div>`; return; }
  const r = out.r;
  if (r.blocked) {
    box.innerHTML = `<div class="callout warn" style="white-space:pre-wrap">🔒 ${esc(r.blocked)}</div>`;
    return;
  }
  const x = r.result;
  const sets = x.columns.length ? [{ columns: x.columns, rows: x.rows, total_rows: x.total_rows, truncated: x.truncated }, ...x.extra_sets] : x.extra_sets;
  const cur = sets[out.set] || sets[0];
  const meta = [`<span>${dur(r.ms)}</span>`];
  if (!x.error && !sets.length) meta.push(`<span><b>${fmt(x.affected)}</b> ${esc(L('baris terpengaruh', 'row(s) affected'))}</span>`);
  if (x.warnings) meta.push(`<span class="badge warn">${x.warnings} warning</span>`);
  if (r.notices?.length) meta.push(`<span class="badge info">${r.notices.length} notice</span>`);
  if (x.sets_omitted) meta.push(`<span class="badge warn">${x.sets_omitted} ${esc(L('result set lain tidak ditampilkan', 'additional result set(s) omitted'))}</span>`);
  box.innerHTML = `
    <div class="res-sql" title="${esc(r.sql)}">${esc(r.sql)}</div>
    <div class="res-meta">${x.error ? '<span class="badge err">error</span>' : `<span class="badge ok">${esc(L('berhasil', 'ok'))}</span>`} ${meta.join(' · ')}
      <span class="spacer"></span>
      <button class="btn small" id="rt-copy-sql">${esc(L('Salin SQL', 'Copy SQL'))}</button>
      <button class="btn small" id="rt-open-query" title="${esc(L('Buka pemanggilan ini di SQL Query', 'Open this call in SQL Query'))}">${esc(L('⌨ Buka di SQL Query', '⌨ Open in SQL Query'))}</button>
      ${cur ? `<button class="btn small" id="rt-copy">${esc(L('Salin hasil', 'Copy result'))}</button>` : ''}</div>
    ${x.error ? `<div class="callout err" style="white-space:pre-wrap">${esc(x.error)}</div>` : ''}
    ${r.notices?.length ? `<div class="callout info" style="white-space:pre-wrap;margin-top:8px"><b>${esc(L('Pesan server (NOTICE)', 'Server messages (NOTICE)'))}</b>\n${r.notices.map(esc).join('\n')}</div>` : ''}
    ${r.outs.length ? `<div class="small" style="margin:10px 0 4px"><b>${esc(L('Parameter keluaran', 'Output parameters'))}</b></div>${roTable(r.outs.map(([n]) => n), [r.outs.map(([, v]) => v)])}` : ''}
    ${sets.length > 1 ? `<div class="tabs res-tabs">${sets.map((s, i) => `<button class="tab ${i === out.set ? 'active' : ''}" data-rtset="${i}">Result ${i + 1}<span class="cnt">${fmt(s.total_rows)}</span></button>`).join('')}</div>` : ''}
    ${cur ? `<div class="res-meta small"><span><b>${fmt(cur.total_rows)}</b> ${esc(L('baris', 'rows'))}${cur.truncated ? ` <span class="badge warn">${esc(L(`ditampilkan ${fmt(cur.rows.length)} pertama`, `showing first ${fmt(cur.rows.length)}`))}</span>` : ''}</span></div>${roTable(cur.columns, cur.rows)}` : ''}
    ${!x.error && !sets.length && !r.outs.length && !(r.notices && r.notices.length) ? `<div class="muted">${esc(L('Selesai — routine tidak mengembalikan data.', 'Done — routine returned no rows.'))}</div>` : ''}`;
  $$('[data-rtset]', box).forEach((b) => b.onclick = () => { out.set = Number(b.dataset.rtset); rtPaintOut(o); });
  $('rt-copy-sql').onclick = () => navigator.clipboard.writeText(r.sql).then(() => toast(L('SQL disalin.', 'SQL copied.')), () => fail(L('Gagal menyalin.', 'Copy failed.')));
  $('rt-open-query').onclick = () => qOpenWith(ds.conn, ds.db, r.sql).catch(fail);
  $('rt-copy')?.addEventListener('click', () => {
    const clean = (v) => (v == null ? 'NULL' : String(v).replace(/[\t\n\r]/g, ' '));
    const tsv = [cur.columns.join('\t'), ...cur.rows.map((row) => row.map(clean).join('\t'))].join('\n');
    navigator.clipboard.writeText(tsv).then(() => toast(L(`${fmt(cur.rows.length)} baris disalin.`, `Copied ${fmt(cur.rows.length)} row(s).`)), () => fail(L('Gagal menyalin.', 'Copy failed.')));
  });
}

/* Nama function/procedure PostgreSQL tanpa daftar argumen: "hitung(a integer)" → "hitung". */
const objBareName = (n) => String(n).replace(/\(.*$/s, '');

async function dsObjDrop() {
  const o = ds.obj;
  const word = dsPg() ? objBareName(o.original) : o.original;
  const ok = await dialog({
    title: L(`Hapus ${getKindLabel(o.kind).toLowerCase()} ${o.original}?`, `Drop ${getKindLabel(o.kind).toLowerCase()} ${o.original}?`),
    body: `<div class="callout err">${L(`⚠ ${esc(getKindLabel(o.kind))} <b>${esc(ds.db)}.${esc(o.original)}</b> akan dihapus permanen. Aplikasi/view/routine lain yang memakainya akan error.`, `⚠ ${esc(getKindLabel(o.kind))} <b>${esc(ds.db)}.${esc(o.original)}</b> will be permanently dropped. Apps/views/routines referencing it will fail.`)}</div>`,
    typeWord: word, yes: tt('common.delete', null, 'Hapus'), danger: true,
  });
  if (!ok) return;
  await api('object_drop', { connId: ds.conn, dbName: ds.db, kind: o.kind, name: o.original, confirm: word });
  toast(L(`${getKindLabel(o.kind)} ${o.original} dihapus.`, `Dropped ${getKindLabel(o.kind).toLowerCase()} ${o.original}.`), 'ok');
  ds.obj = null;
  await getObjs(ds.conn, ds.db, true);
  if (o.kind === 'VIEW') await getTables(ds.conn, ds.db, true);
  dsRenderTables();
  dsEmptyEditor();
}

/* =====================================================================
   SQL Query
   ===================================================================== */
const Q_SESSION = 'ui-' + Math.random().toString(36).slice(2);
const Q_STARTER = K('-- Tulis query di sini, lalu tekan ⌘↵\nSELECT 1;');
// Daftar query tersimpan/riwayat dipakai bersama; editor, koneksi, mode, sesi & hasil milik tiap tab.
const qg = { side: 'saved', saved: [], history: [], tabs: [], seq: 0 };
let qs = null;   // tab aktif

function qFreeNum(want) {
  const used = new Set(qg.tabs.map((t) => t.num));
  if (want > 0 && !used.has(want)) return want;
  let n = 1;
  while (used.has(n)) n++;
  return n;
}
function qAddTab(init = {}) {
  const key = ++qg.seq;
  const host = document.createElement('div');
  host.className = 'q-ed';
  host.hidden = true;
  $('q-editor').appendChild(host);
  const t = {
    key, host, session: `${Q_SESSION}-${key}`,
    num: qFreeNum(Number(init.num)),   // nomor "Query N": pakai nomor terkecil yang kosong, bukan terus bertambah
    label: init.label || '',           // nama tab buatan pengguna (tab yang belum disimpan)
    id: init.id || null, name: init.name || '', base: init.base ?? '',
    conn: init.conn ?? qs?.conn ?? '', db: init.db ?? qs?.db ?? '',
    mode: ['read', 'tx', 'auto'].includes(init.mode) ? init.mode : 'read',   // tab baru selalu mulai di mode aman
    max: String(init.max || qs?.max || '1000'),
    inTx: false, running: false, results: [], resTab: 0, grid: null, out: null, editor: null,
  };
  t.editor = sqlEditor(host, {
    value: init.sql ?? '',
    height: 280,
    onChange: () => qOnChange(t),
    onRun: () => qRun(false),
    onRunAll: () => qRun(true),
    onSave: () => qSave(false).catch(fail),
    complete: (cx) => sqlComplete(t.conn, t.db, cx),
  });
  qg.tabs.push(t);
  return t;
}

function qInit() {
  const saved = ls.get('q.tabs', null);
  let list = Array.isArray(saved?.tabs) && saved.tabs.length ? saved.tabs : null;
  if (!list) {
    // Migrasi dari versi satu-editor (q.draft).
    const d = ls.get('q.draft', null), mode = ls.get('q.mode', 'read');
    list = [d ? { sql: d.sql, id: d.id, name: d.name, base: d.base ?? '', mode } : { sql: Q_STARTER, base: Q_STARTER, mode }];
  }
  list.forEach((x) => qAddTab(x));
  qActivate(qg.tabs[Math.min(Math.max(Number(saved?.active) || 0, 0), qg.tabs.length - 1)]);
}

let qPersistT = 0;
function qPersist() {
  clearTimeout(qPersistT);
  qPersistT = setTimeout(() => ls.set('q.tabs', {
    active: qg.tabs.indexOf(qs),
    tabs: qg.tabs.map((t) => ({ sql: t.editor.value, num: t.num, label: t.label, id: t.id, name: t.name, base: t.base, conn: t.conn, db: t.db, mode: t.mode, max: t.max })),
  }), 400);
}

function qActivate(t) {
  if (!t) return t;
  if (qs && qs !== t) qs.host.hidden = true;
  qs = t;
  t.host.hidden = false;
  $('q-mode').value = t.mode;
  qModeClass();
  $('q-max').value = t.max;
  qPaintRunning();
  $('q-tx').hidden = !t.inTx;
  qTitle();
  qPaintOut();
  qRenderTabs();
  qRenderSide();
  qPersist();
  qApplyConn(t).catch(fail);
  if (currentView === 'query') setTimeout(() => qs === t && t.editor.focus(), 0);
  return t;
}
const qNewTab = (init = {}) => qActivate(qAddTab(init));
function qCycle(dir) {
  const i = qg.tabs.indexOf(qs), n = qg.tabs.length;
  if (n > 1) qActivate(qg.tabs[(i + dir + n) % n]);
}
const qTabLabel = (t) => t.name || t.label || `Query ${t.num}`;

// Tab yang belum dipakai (tanpa query tersimpan, belum diubah, belum ada hasil) boleh diisi ulang; selain itu buka tab baru.
const qPristine = (t) => !t.id && !t.running && !t.inTx && !t.out && !gridPending(t) && (!qDirty(t) || !t.editor.value.trim());
const qTarget = () => (qPristine(qs) ? qs : qNewTab());

async function qCloseTab(t) {
  if (t.running) return fail(L(`Query di tab "${qTabLabel(t)}" masih berjalan — klik Batalkan dulu.`, `Query in tab "${qTabLabel(t)}" is still running — cancel it first.`));
  const msgs = [];
  if (t.inTx) msgs.push(L('⚠ <b>Transaksi terbuka</b> akan di-<b>ROLLBACK</b> — perubahan yang belum di-commit dibatalkan.', '⚠ <b>Open transaction</b> will be <b>ROLLED BACK</b> — uncommitted changes will be lost.'));
  if (qDirty(t) && t.editor.value.trim()) msgs.push(t.id ? L(`Perubahan pada <b>${esc(t.name)}</b> belum disimpan.`, `Unsaved changes to <b>${esc(t.name)}</b> will be lost.`) : L('Query di tab ini belum disimpan.', 'Query in this tab is unsaved.'));
  if (gridPending(t)) msgs.push(L(`${gridRowsChanged(t)} baris yang diubah di grid belum disimpan.`, `${gridRowsChanged(t)} edited row(s) in the grid are unsaved.`));
  if (msgs.length && !(await dialog({ title: L(`Tutup tab "${qTabLabel(t)}"?`, `Close tab "${qTabLabel(t)}"?`), body: msgs.map((m) => `<p>${m}</p>`).join(''), yes: L('Tutup tab', 'Close tab'), no: tt('common.cancel', null, 'Batal'), danger: true }))) return;
  if (t.running || !qg.tabs.includes(t)) return;
  api('query_close', { session: t.session }).catch(() => {});   // lepas koneksi sesi (ROLLBACK bila transaksi masih terbuka)
  const i = qg.tabs.indexOf(t);
  qg.tabs.splice(i, 1);
  t.host.remove();
  if (!qg.tabs.length) qAddTab({});
  if (qs === t) { qs = null; qActivate(qg.tabs[Math.min(i, qg.tabs.length - 1)]); }
  else { qRenderTabs(); qPersist(); }
}

function qRenderTabs() {
  const connName = (id) => conns.find((c) => c.id === id)?.name || '';
  $('q-tabs').innerHTML = qg.tabs.map((t) => {
    const where = [connName(t.conn), t.db].filter(Boolean).join(' · ');
    const st = t.running ? `<span class="dot run" title="${esc(L('Sedang berjalan', 'Running'))}"></span>` : t.inTx ? `<span class="dot warn" title="${esc(L('Transaksi terbuka', 'Open transaction'))}"></span>` : '';
    return `<div class="q-tab ${t === qs ? 'active' : ''}" role="tab" data-qtab="${t.key}" title="${esc(qTabLabel(t) + (where ? '\n' + where : ''))}">
      ${st}<span class="lbl">${esc(qTabLabel(t))}</span>${t.id && qDirty(t) ? '<span class="q-tab-dirty">●</span>' : ''}
      <button class="q-tab-x" data-qclose="${t.key}" title="${esc(L('Tutup tab', 'Close tab'))}">×</button></div>`;
  }).join('') + `<button class="q-tab-add" id="q-tab-add" title="${esc(tt('q.new_tab_title', null, 'Tab baru (⌘T)'))}">＋</button>`;
  $('q-tabs').querySelector('.q-tab.active')?.scrollIntoView({ block: 'nearest', inline: 'nearest' });
}
const qTabByKey = (k) => qg.tabs.find((t) => t.key === Number(k));
$('q-tabs').addEventListener('click', (e) => {
  const x = e.target.closest('[data-qclose]');
  if (x) { e.stopPropagation(); const t = qTabByKey(x.dataset.qclose); if (t) qCloseTab(t).catch(fail); return; }
  if (e.target.closest('#q-tab-add')) { qNewTab(); return; }
  const tb = e.target.closest('[data-qtab]');
  if (tb) { const t = qTabByKey(tb.dataset.qtab); if (t && t !== qs) qActivate(t); }
});
$('q-tabs').addEventListener('auxclick', (e) => {   // klik tengah = tutup tab
  const tb = e.target.closest('[data-qtab]');
  if (tb && e.button === 1) { e.preventDefault(); const t = qTabByKey(tb.dataset.qtab); if (t) qCloseTab(t).catch(fail); }
});
$('q-tabs').addEventListener('dblclick', (e) => {
  if (e.target === $('q-tabs')) return void qNewTab();
  const tb = e.target.closest('[data-qtab]');
  if (tb && !e.target.closest('[data-qclose]')) { const t = qTabByKey(tb.dataset.qtab); if (t) qRename(t).catch(fail); }
});

/* Ganti nama tab. Tab yang sudah tersimpan ikut mengganti nama query tersimpannya (isi tersimpan tidak disentuh). */
async function qRename(t) {
  const ok = await dialog({
    title: L('Ganti nama tab', 'Rename tab'),
    body: `<label>${esc(L('Nama tab', 'Tab name'))}<input id="qr-name" value="${esc(t.name || t.label)}" placeholder="Query ${t.num}" maxlength="80"></label>
      <p class="hint">${esc(t.id ? L('Query ini sudah tersimpan — nama di daftar "Tersimpan" ikut berubah.', 'This query is saved — renaming updates it in the "Saved" list too.') : L('Kosongkan untuk kembali ke nama otomatis. Klik Simpan agar query bisa dimuat lagi nanti.', 'Leave blank for default numbering. Save the query to keep it across sessions.'))}</p>`,
    yes: L('Simpan nama', 'Save name'),
  });
  if (!ok || !qg.tabs.includes(t)) return;
  const name = $('qr-name').value.trim();
  if (t.id) {
    if (!name) return fail(L('Nama query tersimpan tidak boleh kosong.', 'Saved query name cannot be empty.'));
    const cur = (await api('query_saved_list')).find((q) => q.id === t.id);
    if (!cur) return fail(L('Query tersimpan tidak ditemukan.', 'Saved query not found.'));
    const saved = await api('query_saved_save', { query: { id: cur.id, name, sql: cur.sql, conn_id: cur.conn_id, db: cur.db } });
    t.name = saved.name;
    if (qg.side === 'saved') await qLoadSide();
  } else t.label = name;
  qRenderTabs();
  if (t === qs) qTitle();
  qPersist();
}

function qOnChange(t) {
  if (t === qs) qTitle();
  const d = !!t.id && qDirty(t);
  if (d !== t._dirty) { t._dirty = d; qRenderTabs(); }
  qPersist();
}
const qDirty = (t = qs) => !!t && t.editor.value !== t.base && !(t.id === null && !t.editor.value.trim());
function qTitle() {
  $('q-title').textContent = qs.name || (qs.label ? L(`${qs.label} (belum disimpan)`, `${qs.label} (unsaved)`) : L('Query baru (belum disimpan)', 'New query (unsaved)'));
  $('q-dirty').textContent = qs.id && qDirty() ? L('● belum disimpan', '● unsaved') : '';
}
function qModeClass() {
  const m = $('q-mode').value;
  $('q-mode').classList.toggle('mode-auto', m === 'auto');
  $('q-mode').classList.toggle('mode-tx', m === 'tx');
}
$('q-mode').addEventListener('change', () => { qs.mode = $('q-mode').value; qModeClass(); qPersist(); });
$('q-max').addEventListener('change', () => { qs.max = $('q-max').value; qPersist(); });
$('q-conn').addEventListener('change', safe(() => { qs.conn = $('q-conn').value; qs.db = ''; renderEnvIndicators(); return qApplyConn(qs); }));
$('q-db').addEventListener('change', () => { qs.db = $('q-db').value; qRenderTabs(); qPersist(); });

onConnRefresh(async (connId) => { if (qs && qs.conn === connId) await qApplyConn(qs); });

/* Samakan pilihan Koneksi/Database di toolbar dengan tab t (abaikan hasil bila tab sudah berganti). */
async function qApplyConn(t) {
  if (!conns.length) return;
  const c = $('q-conn'), d = $('q-db');
  if (!t.conn || !conns.some((x) => x.id === t.conn)) t.conn = c.value || (conns.find((x) => x.role !== 'source') || conns[0]).id;
  if (c.value !== t.conn) { c.value = t.conn; syncCombo(c); }
  renderEnvIndicators();
  const tok = (t.applyTok = (t.applyTok || 0) + 1);
  const current = () => qs === t && t.applyTok === tok;   // hanya pemanggilan terakhir untuk tab aktif yang dipakai
  d.disabled = true;
  let dbs;
  try { dbs = await getDbs(t.conn); }
  finally { if (current()) { d.disabled = false; syncCombo(d); } }
  if (!current()) return;
  const cc = conns.find((x) => x.id === t.conn);
  const eng = connEngine(cc);
  const fallbackDb = eng === 'sqlite' ? (dbs[0] || '') : eng === 'postgres' ? (dbs.includes('public') ? 'public' : (dbs[0] || '')) : cc?.default_db;
  setOptions(d, `<option value="">${esc(eng === 'postgres' ? L('Pilih schema…', 'Select schema…') : L('Pilih database…', 'Select database…'))}</option>` + dbs.map((x) => `<option>${esc(x)}</option>`).join(''), t.db || fallbackDb);
  t.db = d.value;
  qRenderTabs();
  qPersist();
}

async function qEnter() {
  if (!qs) return;
  await qApplyConn(qs);
  await qLoadSide();
  qRefreshTx(qs);
  setTimeout(() => qs.editor.focus(), 30);
}

async function qOpenWith(connId, dbName, sql) {
  await go('query');
  if (currentView !== 'query') return;
  const t = qTarget();
  t.id = null; t.name = ''; t.base = '';
  t.editor.value = sql;
  qOnChange(t);
  await qSetConnDb(connId, dbName);
  if (qs === t) qRun(true);
}

async function qSetConnDb(connId, dbName) {
  const t = qs;
  if (connId && conns.some((c) => c.id === connId)) {
    t.conn = connId; t.db = dbName || '';
    ls.set('sel.q-conn', connId);
    if (dbName) ls.set('sel.q-db', dbName);
    await qApplyConn(t);
  }
}

function qPaintRunning() {
  const on = qs.running;
  $('q-run').disabled = $('q-run-all').disabled = on;
  $('q-run').classList.toggle('busy', on);
  $('q-cancel').hidden = !on;
}
function qSetRunning(t, on) { t.running = on; if (t === qs) qPaintRunning(); qRenderTabs(); }
function qSetTx(t, on) { t.inTx = !!on; if (t === qs) $('q-tx').hidden = !t.inTx; qRenderTabs(); }
async function qRefreshTx(t = qs) { try { qSetTx(t, await api('query_status', { session: t.session })); } catch { /* abaikan */ } }

$('q-run').onclick = () => qRun(false);
$('q-run-all').onclick = () => qRun(true);
$('q-cancel').onclick = () => { T.core.invoke('query_cancel', { session: qs.session }); toast(L('Menghentikan query di server…', 'Canceling query on server…')); };
$('q-commit').onclick = (e) => { const t = qs; busy(e.currentTarget, async () => { await api('query_finish', { session: t.session, commit: true }); qSetTx(t, false); toast(L('Transaksi di-COMMIT — perubahan permanen.', 'Transaction COMMITTED — changes are permanent.'), 'ok'); }); };
$('q-rollback').onclick = (e) => { const t = qs; busy(e.currentTarget, async () => {
  const warn = await api('query_finish', { session: t.session, commit: false });
  qSetTx(t, false);
  if (warn) { await dialog({ title: L('Rollback tidak sepenuhnya berhasil', 'Rollback incomplete'), body: `<div class="callout err">⚠ ${esc(warn)}</div>`, yes: L('Mengerti', 'Got it'), hideNo: true }); }
  else toast(L('Transaksi di-ROLLBACK — semua perubahan dibatalkan.', 'Transaction ROLLED BACK — all changes discarded.'), 'ok');
}); };

const getKindBadgeMap = () => ({ read: [L('BACA', 'READ'), 'ok'], use: ['USE', ''], write: [L('UBAH DATA', 'WRITE'), 'warn'], ddl: [L('STRUKTUR', 'DDL'), 'err'], tx: [L('TRANSAKSI', 'TX'), 'info'], other: [L('LAINNYA', 'OTHER'), 'warn'] });
const kindBadge = (k) => { const [l, c] = getKindBadgeMap()[k] || [k, '']; return `<span class="badge ${c}">${esc(l)}</span>`; };

async function qConfirm(r, mode) {
  const risky = r.plan.some(([, c]) => c.risk);
  const ddlInTx = mode === 'tx' && r.plan.some(([, c]) => c.kind === 'ddl');
  const writes = r.plan.filter(([, c]) => c.kind !== 'read' && c.kind !== 'use').length;
  return dialog({
    title: L(`Jalankan ${r.plan.length} statement?`, `Run ${r.plan.length} statement(s)?`),
    wide: true,
    body: `
      <div class="callout ${mode === 'auto' ? 'err' : 'warn'}">${mode === 'tx'
        ? L(`↩ Mode <b>Transaksi</b>: ${writes} perubahan ditahan sampai Anda klik <b>Commit</b>; bisa dibatalkan dengan <b>Rollback</b>.${ddlInTx ? '<br><b>Perhatian:</b> statement STRUKTUR (CREATE/ALTER/DROP) otomatis meng-commit transaksi dan tidak bisa di-rollback.' : ''}`,
          `↩ <b>Transaction</b> mode: ${writes} change(s) held until you click <b>Commit</b>; reversible with <b>Rollback</b>.${ddlInTx ? '<br><b>Note:</b> DDL statements (CREATE/ALTER/DROP) auto-commit the transaction and cannot be rolled back.' : ''}`)
        : L(`⚡ Mode <b>Auto-commit</b>: ${writes} perubahan <b>langsung permanen</b> dan tidak bisa dibatalkan.`,
          `⚡ <b>Auto-commit</b> mode: ${writes} change(s) are <b>immediately permanent</b> and cannot be undone.`)}</div>
      <div class="table-wrap" style="max-height:340px"><table>
        <thead><tr><th>#</th><th>${esc(L('Jenis', 'Kind'))}</th><th>Statement</th></tr></thead>
        <tbody>${r.plan.map(([sql, c], i) => `<tr><td class="rn">${i + 1}</td><td>${kindBadge(c.kind)}</td><td><div class="mono">${esc(sql)}</div>${c.risk ? `<div class="danger-text small">⛔ ${esc(c.risk)}</div>` : ''}</td></tr>`).join('')}</tbody>
      </table></div>`,
    ack: risky || ddlInTx || mode === 'auto' ? L('Saya sudah memeriksa statement di atas dan memahami akibatnya.', 'I have reviewed these statements and understand their effects.') : null,
    yes: mode === 'tx' ? L('Jalankan dalam transaksi', 'Run in transaction') : L('Jalankan', 'Run'),
    danger: risky || mode === 'auto',
  });
}

async function qRun(all) {
  const t = qs;
  if (!t || t.running) return;
  if (!(await gridConfirmDiscard(t))) return;
  if (t === qs) { t.conn = $('q-conn').value; t.db = $('q-db').value; t.mode = $('q-mode').value; t.max = $('q-max').value; }
  if (!t.conn) return fail(L('Pilih koneksi dulu.', 'Select a connection first.'));
  const sel = all ? '' : t.editor.selection();
  const sql = (sel.trim() ? sel : t.editor.value).trim();
  if (!sql) return fail(L('Editor masih kosong.', 'Editor is empty.'));
  const spec = { session: t.session, conn_id: t.conn, db: t.db || '', sql, mode: t.mode, max_rows: Number(t.max) || 1000, confirmed: false };
  qSetRunning(t, true);
  qSetOut(t, { html: `<div class="card muted">${esc(L('Menjalankan…', 'Running…'))}</div>` });
  try {
    let r = await api('query_run', { spec });
    if (r.needs_confirm) {
      qSetRunning(t, false);
      if (t !== qs) qActivate(t);   // konfirmasi selalu ditampilkan bersama tab-nya
      if (!(await qConfirm(r, spec.mode))) { qSetOut(t, { html: `<div class="card muted">${esc(L('Dibatalkan — tidak ada yang dijalankan.', 'Canceled — nothing executed.'))}</div>` }); return; }
      spec.confirmed = true;
      qSetRunning(t, true);
      r = await api('query_run', { spec });
    }
    qRenderResults(t, r, !!sel.trim());
    qSetTx(t, r.in_tx);
    if (r.results?.some((x) => x.kind === 'ddl')) sqlCacheDrop(spec.conn_id);   // struktur berubah → saran memuat ulang metadata
  } catch (e) {
    qSetOut(t, { html: `<div class="card"><div class="callout err" style="white-space:pre-wrap">${esc(e)}</div></div>` });
    qRefreshTx(t);
  } finally {
    qSetRunning(t, false);
    if (qg.side === 'history') qLoadSide().catch(() => {});
  }
}

function qSetOut(t, out) { t.out = out; if (t === qs) qPaintOut(); }
function qPaintOut() {
  const o = qs.out, box = $('q-results');
  if (!o) box.innerHTML = '';
  else if (o.html != null) box.innerHTML = o.html;
  else if (o.blocked != null) {
    box.innerHTML = `<div class="card"><div class="callout warn" style="white-space:pre-wrap">🔒 ${esc(o.blocked)}</div>
      ${qs.mode === 'read' ? `<button class="btn small" id="q-to-tx">${esc(L('Ganti ke mode Transaksi', 'Switch to Transaction mode'))}</button>` : ''}</div>`;
    $('q-to-tx')?.addEventListener('click', () => { $('q-mode').value = 'tx'; $('q-mode').dispatchEvent(new Event('change')); toast(L('Mode Transaksi aktif — jalankan lagi.', 'Transaction mode enabled — run again.')); });
  } else qPaintResults(o.r, o.selection);
}

function qRenderResults(t, r, selection) {
  if (r.blocked) { qSetOut(t, { blocked: r.blocked }); return; }
  // CALL dengan beberapa result set: tiap result set tambahan jadi tab sendiri (hanya baca).
  const flat = [];
  for (const x of r.results) {
    flat.push(x.extra_sets?.length ? { ...x, set_no: 1 } : x);
    (x.extra_sets || []).forEach((s, k) => flat.push({
      ...x, ...s, set_no: k + 2, extra_sets: [], edit: null, edit_sources: [], edit_join: false, locked_cells: [], affected: 0, last_insert_id: null, warnings: 0, info: '',
      edit_reason: L('Hanya baca: result set tambahan dari CALL', 'Read-only: extra result set from CALL'),
    }));
  }
  r = { ...r, results: flat };
  t.results = r.results;
  t.grid = null;
  const errIdx = r.results.findIndex((x) => x.error);
  const lastSel = r.results.map((x, i) => (x.columns.length ? i : -1)).filter((i) => i >= 0).pop();
  t.resTab = errIdx >= 0 ? errIdx : lastSel ?? r.results.length - 1;
  qSetOut(t, { r, selection });
}

function qPaintResults(r, selection) {
  const errs = r.results.filter((x) => x.error).length;
  $('q-results').innerHTML = `
    <div class="card">
      <div class="res-meta">
        <b>${r.results.filter((x) => (x.set_no || 1) === 1).length} statement ${selection ? esc(L('(teks terpilih)', '(selection)')) : ''}</b> · ${dur(r.total_ms)}
        ${errs ? `<span class="badge err">${errs} error</span>` : `<span class="badge ok">${esc(L('berhasil', 'ok'))}</span>`}
        ${r.not_run ? `<span class="badge warn">${r.not_run} ${esc(L('statement berikutnya tidak dijalankan', 'subsequent statement(s) not executed'))}</span>` : ''}
        ${r.in_tx ? `<span class="badge warn">${esc(L('transaksi terbuka', 'open transaction'))}</span>` : ''}
      </div>
      <div class="tabs res-tabs">${r.results.map((x, i) => `<button class="tab ${i === qs.resTab ? 'active' : ''}" data-res="${i}" title="${esc(x.sql)}"><span class="dot ${x.error ? 'err' : 'ok'}"></span>${x.index + 1}. ${esc(x.sql.split(' ')[0].toUpperCase())}${x.set_no ? ` · set ${x.set_no}` : ''}${x.columns.length ? `<span class="cnt">${fmt(x.total_rows)}</span>` : ''}</button>`).join('')}</div>
      <div id="q-res-panel"></div>
    </div>`;
  $$('[data-res]', $('q-results')).forEach((b) => b.onclick = async () => { if (!(await gridConfirmDiscard())) return; qs.grid = null; qs.resTab = Number(b.dataset.res); $$('[data-res]', $('q-results')).forEach((x) => x.classList.toggle('active', x === b)); qRenderPanel(); });
  qRenderPanel();
}

const gridPending = (t = qs) => {
  const g = t.grid;
  return g ? Object.values(g.edits).reduce((n, r) => n + Object.keys(r).length, 0) + g.del.size + g.added.length : 0;
};
const gridRowsChanged = (t = qs) => {
  const g = t.grid, x = t.results?.[g?.idx];
  // JOIN: beberapa baris hasil bisa berisi baris tabel yang sama → dihitung sekali.
  const id = (r) => (x?.edit_join && x.edit ? JSON.stringify(rowKeyVals(x, r)) : String(r));
  return g ? new Set([...Object.keys(g.edits).filter((r) => Object.keys(g.edits[r]).length), ...g.del].map(id)).size + g.added.length : 0;
};
async function gridConfirmDiscard(t = qs) {
  if (!gridPending(t)) return true;
  if (t !== qs) qActivate(t);
  return dialog({ title: L('Buang perubahan data?', 'Discard grid edits?'), body: `<p>${esc(L(`Ada ${gridRowsChanged(t)} baris yang diubah di grid dan belum disimpan.`, `${gridRowsChanged(t)} edited row(s) in the grid have not been saved.`))}</p>`, yes: L('Buang perubahan', 'Discard'), no: L('Kembali', 'Go back'), danger: true });
}
/* Hasil JOIN: `edit_sources` = tabel di hasil; `edit` = info tabel yang sedang dipilih. Kunci baris = JSON nilai kunci. */
const editSrc = (x) => x.edit_src ?? (x.edit_sources || []).findIndex((s) => s.info);
const setEditSrc = (x, i) => { const s = x.edit_sources?.[i]; if (s?.info) { x.edit_src = i; x.edit = s.info; } return x; };
const rowKeyVals = (x, r) => x.edit.key_idx.map((i) => x.rows[r][i]);
/* Hasil yang dimuat ulang tetap memakai tabel yang sebelumnya dipilih. */
const reloadedResult = (old, fresh) => setEditSrc({ ...fresh, index: old.index }, editSrc(old));
const newGrid = (idx) => ({ idx, editing: false, edits: {}, del: new Set(), added: [] });

function qRenderPanel() {
  const x = qs.results[qs.resTab];
  if (!x) return;
  if (!qs.grid || qs.grid.idx !== qs.resTab) qs.grid = newGrid(qs.resTab);
  const g = qs.grid, e = x.edit, editing = !!(e && g.editing);
  const locked = new Set((x.locked_cells || []).map(([r, c]) => r + ':' + c));
  const meta = [kindBadge(x.kind), `<span>${dur(x.ms)}</span>`];
  const off = x.offset || 0, pageable = x.kind === 'read' && !x.set_no && !x.error && (off > 0 || x.truncated);
  if (x.columns.length) meta.push(`<span><b>${fmt(x.total_rows)}</b> ${esc(L('baris', 'rows'))}${off || x.truncated ? ` <span class="badge warn">${esc(L(`ditampilkan ${fmt(off + (x.rows.length ? 1 : 0))}–${fmt(off + x.rows.length)}`, `showing ${fmt(off + (x.rows.length ? 1 : 0))}–${fmt(off + x.rows.length)}`))}</span>` : ''}</span>`);
  else if (!x.error) meta.push(`<span><b>${fmt(x.affected)}</b> ${esc(L('baris terpengaruh', 'row(s) affected'))}</span>`);
  if (x.last_insert_id) meta.push(`<span>${esc(L('ID terakhir:', 'Last insert ID:'))} <b>${x.last_insert_id}</b></span>`);
  if (x.warnings) meta.push(`<span class="badge warn">${x.warnings} warning</span>`);
  if (x.info) meta.push(`<span class="muted">${esc(x.info)}</span>`);
  if (x.sets_omitted) meta.push(`<span class="badge warn">${x.sets_omitted} ${esc(L('result set lain tidak ditampilkan', 'other result set(s) omitted'))}</span>`);

  let bar = '';
  if (x.columns.length) {
    if (pageable) bar += `<button class="btn small" id="q-prev" ${off > 0 ? '' : 'disabled'} title="${esc(L('Halaman sebelumnya', 'Previous page'))}">${esc(L('‹ Sebelumnya', '‹ Previous'))}</button><button class="btn small" id="q-next" ${x.truncated ? '' : 'disabled'} title="${esc(L('Halaman berikutnya', 'Next page'))}">${esc(L('Berikutnya ›', 'Next ›'))}</button><span class="hint">${fmt(x.rows.length)} ${esc(L('baris per halaman (atur lewat "Maks. baris tampil")', 'rows per page (change via "Max displayed rows")'))}</span>`;
    // JOIN: pilih satu tabel yang diedit; tabel yang tidak bisa diedit tampil nonaktif beserta alasannya.
    const srcs = x.edit_join ? x.edit_sources || [] : [];
    const srcPick = srcs.length ? `<label class="inline-label"><span>${esc(L('Edit tabel', 'Edit table'))}</span><select id="g-src">${srcs.map((s, i) => `<option value="${i}" ${i === editSrc(x) ? 'selected' : ''} ${s.info ? '' : 'disabled'}>${s.info ? '' : '🔒 '}${esc(s.label)}</option>`).join('')}</select></label>` : '';
    const srcWhy = srcs.filter((s) => !s.info).map((s) => `<span class="hint">🔒 <code>${esc(s.label)}</code>: ${esc(s.reason || '')}</span>`).join('');
    if (!e) bar += `<span class="hint" title="${esc(x.edit_reason || '')}">🔒 ${esc((x.edit_reason || L('Hanya baca', 'Read-only')).replace(/^(Hanya baca|Read-only): /, L('Hanya baca — ', 'Read-only — ')))}</span>`;
    else if (!editing) bar += `${srcPick}<button class="btn small" id="g-edit">${esc(L('✎ Edit data', '✎ Edit rows'))}</button><span class="hint">${esc(L('tabel', 'table'))} <code>${esc(e.schema)}.${esc(e.table)}</code> · ${esc(L('kunci', 'key'))} <code>${esc(e.key.join(', '))}</code>${e.engine && !['InnoDB', 'PostgreSQL', 'SQLite'].includes(e.engine) ? ` · <span class="danger-text">${esc(e.engine)} ${esc(L('non-transaksional', 'non-transactional'))}</span>` : ''}</span>`;
    else {
      const n = gridRowsChanged();
      bar += `<span class="badge acc">${esc(L('✎ MODE EDIT ·', '✎ EDIT MODE ·'))} ${esc(e.table)}</span>
        ${x.edit_join ? srcPick : `<button class="btn small" id="g-add">${esc(L('+ Baris', '+ Row'))}</button>`}
        <span class="spacer"></span>
        <span class="small ${n ? '' : 'muted'}">${esc(n ? L(`${n} baris berubah`, `${n} row(s) changed`) : L('Klik dua kali sel untuk mengedit', 'Double-click a cell to edit'))}</span>
        <button class="btn small ghost" id="g-revert" ${n ? '' : 'disabled'}>${esc(L('Batalkan perubahan', 'Discard changes'))}</button>
        <button class="btn small go" id="g-save" ${n ? '' : 'disabled'}>${esc(L('Simpan perubahan', 'Save changes'))}</button>
        <button class="btn small" id="g-done">${esc(L('Selesai', 'Done'))}</button>`;
    }
    if (e) bar += srcWhy;
  }
  // LEFT JOIN tanpa pasangan: kunci NULL, tidak ada baris tabel yang bisa diubah.
  const noRow = (r) => !!e && rowKeyVals(x, r).some((v) => v == null);
  const num = numericCols(x.columns, x.rows);
  const cellHtml = (v, cls, attrs, c) => dataCell(v, c != null && num[c], cls, attrs);
  const colEditable = (c) => editing && e.columns[c]?.editable;
  const head = x.columns.map((c, i) => {
    const ki = e ? (e.key_idx.includes(i) ? `<span class="ki" title="${esc(L('Kolom kunci', 'Key column'))}">🔑</span>` : !e.columns[i]?.editable ? `<span class="ki" title="${esc(e.columns[i]?.reason || '')}">🔒</span>` : '') : '';
    return `<th class="${num[i] ? 'num' : ''}">${esc(c)}${editing ? ki : ''}</th>`;
  }).join('');
  const body = x.rows.map((row, r) => {
    const del = editing && g.del.has(r), none = editing && noRow(r);
    const tds = row.map((v, c) => {
      const ed = g.edits[r] && Object.prototype.hasOwnProperty.call(g.edits[r], c);
      const val = ed ? g.edits[r][c] : v;
      const can = colEditable(c) && !locked.has(r + ':' + c) && !del && !none;
      return cellHtml(val, `${can ? 'ce' : editing ? 'lk' : ''} ${ed ? 'chg' : ''}`, `data-qr="${r}" data-qc="${c}"${can ? ` tabindex="0" data-r="${r}" data-c="${c}"` : ''}`, c);
    }).join('');
    const act = editing && !x.edit_join ? `<td class="act"><button class="btn icon ghost" data-gdel="${r}" title="${esc(del ? L('Batal hapus', 'Undo delete') : L('Tandai hapus', 'Mark for delete'))}">${del ? '↺' : '🗑'}</button></td>` : '';
    return `<tr class="${del ? 'rdel' : ''}">${act}<td class="rn">${off + r + 1}</td>${tds}</tr>`;
  }).join('');
  const added = editing ? g.added.map((nr, i) => `<tr class="radd"><td class="act"><button class="btn icon ghost" data-gaddrm="${i}" title="${esc(L('Hapus baris baru', 'Remove new row'))}">✕</button></td><td class="rn">+</td>${x.columns.map((_, c) => {
    const can = e.columns[c]?.editable;
    const has = Object.prototype.hasOwnProperty.call(nr, c);
    if (!can) return `<td class="lk muted small" data-qn="${i}" data-qc="${c}">${esc(e.columns[c]?.auto_increment ? L('otomatis', 'auto') : '—')}</td>`;
    return has ? cellHtml(nr[c], 'ce chg', `tabindex="0" data-qn="${i}" data-qc="${c}" data-n="${i}" data-c="${c}"`, c) : `<td class="ce muted small" tabindex="0" data-qn="${i}" data-qc="${c}" data-n="${i}" data-c="${c}">${esc(e.columns[c].auto_increment ? L('otomatis', 'auto') : e.columns[c].has_default ? 'DEFAULT' : L('⚠ wajib', '⚠ required'))}</td>`;
  }).join('')}</tr>`).join('') : '';

  $('q-res-panel').innerHTML = `
    <div class="res-sql" title="${esc(x.sql)}">${esc(x.sql)}</div>
    <div class="res-meta">${meta.join(' · ')}${x.columns.length ? `<span class="spacer"></span><span class="hint small">${esc(tt(editing ? 'val.inspect_edit_hint' : 'val.inspect_hint', null, ''))}</span><button class="btn small" id="q-copy">${esc(L('Salin hasil', 'Copy result'))}</button><button class="btn small" id="q-exp-csv">CSV</button><button class="btn small" id="q-exp-xlsx">Excel</button>` : ''}</div>
    ${x.error ? `<div class="callout err" style="white-space:pre-wrap">${esc(x.error)}</div>` : ''}
    ${bar ? `<div class="grid-bar">${bar}</div>` : ''}
    ${x.columns.length ? `<div class="table-wrap data"><table class="datagrid data-table ${editing ? 'editing-grid' : ''}">
      <thead><tr>${editing && !x.edit_join ? '<th></th>' : ''}<th class="rn">#</th>${head}</tr></thead>
      <tbody id="g-body">${body}${added}${!x.rows.length && !g.added.length ? `<tr><td colspan="${x.columns.length + 2}" class="muted">${esc(L('0 baris.', '0 rows.'))}</td></tr>` : ''}</tbody>
    </table></div>` : ''}`;

  attachColResize($('q-res-panel').querySelector('table.data-table'));
  $('q-prev')?.addEventListener('click', () => qPage(-1).catch(fail));
  $('q-next')?.addEventListener('click', () => qPage(1).catch(fail));
  $('q-copy')?.addEventListener('click', () => {
    const clean = (v) => (v == null ? 'NULL' : String(v).replace(/[\t\n\r]/g, ' '));
    const tsv = [x.columns.join('\t'), ...x.rows.map((r) => r.map(clean).join('\t'))].join('\n');
    navigator.clipboard.writeText(tsv).then(() => toast(L(`${fmt(x.rows.length)} baris disalin — bisa ditempel ke Excel/Numbers.`, `Copied ${fmt(x.rows.length)} row(s) — ready to paste into Excel/Numbers.`)), () => fail(L('Gagal menyalin.', 'Copy failed.')));
  });
  $('q-exp-csv')?.addEventListener('click', () => safe(() => exportRowsViaDialog('csv', x.columns, x.rows, 'hasil_query'))());
  $('q-exp-xlsx')?.addEventListener('click', () => safe(() => exportRowsViaDialog('xlsx', x.columns, x.rows, 'hasil_query'))());
  $('g-edit')?.addEventListener('click', () => {
    g.editing = true; qRenderPanel();
    toast(qs.inTx
      ? L('Mode edit aktif di dalam transaksi terbuka — perubahan baru permanen setelah Commit dan bisa di-Rollback.', 'Edit mode active inside open transaction — changes persist after Commit and can be Rolled Back.')
      : L('Mode edit aktif. Klik dua kali sel untuk mengubah; perubahan baru tersimpan setelah "Simpan perubahan".', 'Edit mode active. Double-click cells to edit; commit with "Save changes".'));
  });
  $('g-src')?.addEventListener('change', async (ev) => {
    const i = Number(ev.target.value);
    if (await gridConfirmDiscard()) { qs.grid = { ...newGrid(qs.resTab), editing }; setEditSrc(x, i); }
    qRenderPanel();
  });
  $('g-done')?.addEventListener('click', async () => { if (await gridConfirmDiscard()) { qs.grid = newGrid(qs.resTab); qRenderPanel(); } });
  $('g-revert')?.addEventListener('click', () => { qs.grid = { ...newGrid(qs.resTab), editing: true }; qRenderPanel(); });
  $('g-add')?.addEventListener('click', () => { g.added.push({}); qRenderPanel(); const last = $$('#g-body tr.radd td.ce'); last[0]?.focus(); });
  $('g-save')?.addEventListener('click', () => gridSave().catch(fail));
  const tb = $('g-body');
  if (!tb) return;
  const openResInspector = (td) => {
    if (td.querySelector('.cell-ed')) return;
    const c = Number(td.dataset.qc);
    const colName = x.columns[c];
    let val = null, rowNum = null;
    if (td.dataset.qn != null) {
      const n = Number(td.dataset.qn);
      const nr = g.added[n];
      val = nr && Object.prototype.hasOwnProperty.call(nr, c) ? nr[c] : null;
    } else if (td.dataset.qr != null) {
      const r = Number(td.dataset.qr);
      rowNum = off + r + 1;
      const ed = editing && g.edits[r] && Object.prototype.hasOwnProperty.call(g.edits[r], c);
      val = ed ? g.edits[r][c] : x.rows[r]?.[c] ?? null;
    }
    const canEdit = editing && td.classList.contains('ce');
    const nullable = Boolean(e?.columns?.[c]?.nullable);
    openValueInspector({
      col: colName,
      rowNum,
      value: val,
      editable: canEdit,
      nullable,
      td,
      onApply: canEdit ? (nextVal) => gridSet(td, nextVal) : null,
    });
  };
  tb.addEventListener('click', (ev) => {
    if (window.getSelection()?.toString()) return;
    const td = ev.target.closest('td[data-qr], td[data-qn]');
    if (td && (!editing || ev.altKey)) { openResInspector(td); return; }
    if (!editing) return;
    const d = ev.target.closest('[data-gdel]');
    if (d) { const r = Number(d.dataset.gdel); g.del.has(r) ? g.del.delete(r) : g.del.add(r); qRenderPanel(); return; }
    const rm = ev.target.closest('[data-gaddrm]');
    if (rm) { g.added.splice(Number(rm.dataset.gaddrm), 1); qRenderPanel(); }
  });
  if (!editing) return;
  tb.addEventListener('dblclick', (ev) => {
    const ce = ev.target.closest('td.ce');
    if (ce) { openCellEditor(ce); return; }
    const lk = ev.target.closest('td.lk');
    if (lk) openResInspector(lk);
  });
  tb.addEventListener('keydown', (ev) => {
    const td = ev.target.closest('td.ce');
    if (!td || ev.target !== td) return;
    if (ev.key === 'Enter') { ev.preventDefault(); openCellEditor(td); }
    else if (ev.key === 'Backspace' || ev.key === 'Delete') { ev.preventDefault(); gridSet(td, null); }
  });
}

/* Halaman hasil: jalankan ulang satu statement baca dengan offset (sesi baca terpisah; sesi tab bila transaksi terbuka). */
async function qPage(dir) {
  const t = qs, idx = t.resTab, x = t.results[idx];
  if (!x || t.running) return;
  const size = x.rows.length || Number(t.max) || 1000;
  const offset = Math.max(0, (x.offset || 0) + dir * (dir > 0 ? size : Number(t.max) || size));
  if (!(await gridConfirmDiscard(t))) return;
  const spec = { session: t.inTx ? t.session : 'grid-' + Q_SESSION, conn_id: t.conn, db: t.db || '', sql: x.full_sql, mode: t.inTx ? 'tx' : 'read', max_rows: Number(t.max) || 1000, offset, confirmed: false };
  const r = await api('query_run', { spec });
  const n = r.results?.[0];
  if (!n || n.error) return fail(n?.error || r.blocked || L('Gagal memuat halaman.', 'Failed to load page.'));
  t.results[idx] = reloadedResult(x, n);
  t.grid = newGrid(idx);
  if (t === qs && t.resTab === idx) qRenderPanel();
}

function gridCellValue(td) {
  const x = qs.results[qs.resTab], g = qs.grid, c = Number(td.dataset.c);
  if (td.dataset.n != null) { const nr = g.added[Number(td.dataset.n)]; return Object.prototype.hasOwnProperty.call(nr, c) ? nr[c] : undefined; }
  const r = Number(td.dataset.r);
  return g.edits[r] && Object.prototype.hasOwnProperty.call(g.edits[r], c) ? g.edits[r][c] : x.rows[r][c];
}

function gridSet(td, val, focusNext) {
  const x = qs.results[qs.resTab], g = qs.grid, c = Number(td.dataset.c);
  const col = x.edit.columns[c];
  if (val === null && !col.nullable) { fail(L(`Kolom ${col.name} tidak boleh NULL.`, `Column ${col.name} cannot be NULL.`)); return false; }
  let key;
  if (td.dataset.n != null) { const n = Number(td.dataset.n); g.added[n][c] = val; key = `[data-n="${n}"][data-c="${c}"]`; }
  else {
    const r = Number(td.dataset.r);
    // JOIN: baris tabel yang sama bisa tampil berkali-kali, jadi semua kemunculannya ikut berubah
    // (juga bila kolom yang sama di-SELECT lebih dari sekali).
    const id = JSON.stringify(rowKeyVals(x, r));
    const rows = x.edit_join ? x.rows.map((_, i) => i).filter((i) => JSON.stringify(rowKeyVals(x, i)) === id) : [r];
    const cols = x.edit_join ? x.edit.columns.map((k, i) => (k.editable && k.name === col.name ? i : -1)).filter((i) => i >= 0) : [c];
    for (const i of rows) {
      g.edits[i] = g.edits[i] || {};
      for (const k of cols) { if (val === x.rows[i][k]) delete g.edits[i][k]; else g.edits[i][k] = val; }
    }
    key = `[data-r="${r}"][data-c="${c}"]`;
  }
  qRenderPanel();
  const cells = $$('#g-body td.ce');
  const cur = document.querySelector('#g-body td' + key);
  const i = cells.indexOf(cur);
  const target = focusNext ? cells[i + 1] || cur : cur;
  target?.focus();
  if (focusNext && target && target !== cur) openCellEditor(target);   // Tab: langsung edit sel berikutnya
  return true;
}

function openCellEditor(td) {
  if (td.querySelector('.cell-ed')) return;
  const x = qs.results[qs.resTab], c = Number(td.dataset.c), col = x.edit.columns[c];
  const cur = gridCellValue(td);
  const text = cur == null ? '' : cur;
  const multi = text.includes('\n') || text.length > 80 || /text|json/i.test(col.data_type);
  td.classList.add('editing');
  td.innerHTML = `<div class="cell-ed">${multi ? '<textarea></textarea>' : '<input>'}${col.nullable ? '<button class="btn" data-null title="Set NULL">NULL</button>' : ''}</div>`;
  const inp = td.querySelector('input,textarea');
  inp.value = text;
  inp.placeholder = cur == null ? 'NULL' : '';
  inp.title = `${col.name} · ${col.data_type}${col.nullable ? '' : ' · NOT NULL'}${multi ? L(' · ⌘↵ simpan', ' · ⌘↵ commit') : ''}`;
  inp.focus();
  inp.select();
  let done = false;
  const commit = (next) => { if (done) return; done = true; gridSet(td, inp.value, next); };
  const cancel = () => { if (done) return; done = true; qRenderPanel(); document.querySelector(`#g-body td[data-c="${c}"]${td.dataset.n != null ? `[data-n="${td.dataset.n}"]` : `[data-r="${td.dataset.r}"]`}`)?.focus(); };
  inp.addEventListener('keydown', (ev) => {
    ev.stopPropagation();
    if (ev.key === 'Escape') { ev.preventDefault(); cancel(); }
    else if (ev.key === 'Tab') { ev.preventDefault(); commit(true); }
    else if (ev.key === 'Enter' && (!multi || isMod(ev))) { ev.preventDefault(); commit(false); }
  });
  inp.addEventListener('blur', () => setTimeout(() => { if (!done && !td.contains(document.activeElement)) commit(false); }, 120));
  td.querySelector('[data-null]')?.addEventListener('mousedown', (ev) => { ev.preventDefault(); done = true; gridSet(td, null); });
}

async function gridSave() {
  const t = qs, idx = t.resTab, x = t.results[idx], g = t.grid, e = x.edit;
  const name = (c) => e.columns[c].name;
  const keyOf = (r) => rowKeyVals(x, r);
  const changes = [], sent = new Set();
  for (const [r, cols] of Object.entries(g.edits)) {
    const ri = Number(r);
    if (g.del.has(ri) || !Object.keys(cols).length) continue;
    let cs = Object.keys(cols);
    if (x.edit_join) {   // satu UPDATE per baris tabel, satu SET per kolom
      const id = JSON.stringify(keyOf(ri));
      if (sent.has(id)) continue;
      sent.add(id);
      cs = cs.filter((c, i) => cs.findIndex((k) => name(k) === name(c)) === i);
    }
    changes.push({ op: 'update', key: keyOf(ri), set: cs.map((c) => [name(c), cols[c]]), orig: cs.map((c) => [name(c), x.rows[ri][c]]) });
  }
  for (const nr of g.added) {
    const missing = e.columns.filter((c, i) => c.editable && !c.has_default && !Object.prototype.hasOwnProperty.call(nr, i)).map((c) => c.name);
    if (missing.length) return fail(L(`Baris baru: kolom wajib belum diisi — ${missing.join(', ')}.`, `New row: required columns missing — ${missing.join(', ')}.`));
    changes.push({ op: 'insert', set: Object.entries(nr).map(([c, v]) => [name(c), v]) });
  }
  for (const r of g.del) changes.push({ op: 'delete', key: keyOf(r) });
  if (!changes.length) return toast(L('Tidak ada perubahan.', 'No changes.'));
  const spec = { conn_id: t.conn, schema: e.schema, table: e.table, key: e.key, changes, confirmed: false, session: t.inTx ? t.session : null, update_only: !!x.edit_join };
  const plan = await api('grid_apply', { spec });
  const risky = g.del.size > 0 || (e.engine && !['InnoDB', 'PostgreSQL', 'SQLite'].includes(e.engine));
  const ok = await dialog({
    title: t.inTx
      ? L(`Terapkan ${changes.length} perubahan ke transaksi ${e.table}?`, `Apply ${changes.length} change(s) to ${e.table} transaction?`)
      : L(`Simpan ${changes.length} perubahan ke ${e.table}?`, `Save ${changes.length} change(s) to ${e.table}?`),
    wide: true,
    body: `<div class="issues" style="margin-bottom:10px">${plan.warnings.map((w) => `<div class="issue ${/DIHAPUS|non-transaksional/.test(w) ? 'error' : 'info'}" style="grid-template-columns:1fr"><span>${esc(w)}</span></div>`).join('')}</div>
      <p class="small muted">${esc(t.inTx
        ? L('Dijalankan dalam transaksi terbuka (SAVEPOINT). Gunakan tombol Commit atau Rollback di toolbar query untuk mengakhiri.', 'Executed inside your open transaction (SAVEPOINT). Use Commit or Rollback in the query toolbar to finish.')
        : L('Dijalankan dalam satu transaksi (strict mode). Bila ada baris yang sudah diubah orang lain sejak dimuat, semua dibatalkan.', 'Executed in a single strict-mode transaction. If a row was concurrently modified, the entire batch rolls back.'))}</p>
      ${x.edit_join ? `<p class="small muted">${esc(L(`Hanya tabel ${e.table} yang diubah. Bila kolom yang dipakai JOIN atau WHERE berubah, baris bisa hilang dari hasil setelah dimuat ulang.`, `Only table ${e.table} is changed. If a column used by JOIN or WHERE changes, rows may disappear from the result after reload.`))}</p>` : ''}
      <pre>${esc(plan.statements.join(';\n') + ';')}</pre>`,
    ack: risky ? L('Saya sudah memeriksa perubahan di atas.', 'I have reviewed the changes above.') : null,
    yes: t.inTx ? L('Terapkan ke Transaksi', 'Apply to Transaction') : tt('common.save', null, 'Simpan'), danger: risky,
  });
  if (!ok) return;
  spec.confirmed = true;
  const btn = $('g-save');
  btn && (btn.disabled = true, btn.classList.add('busy'));
  let res;
  try { res = await api('grid_apply', { spec }); }
  catch (err) {
    await dialog({ title: L('Perubahan tidak disimpan', 'Changes not saved'), wide: true, hideNo: true, yes: tt('common.close', null, 'Tutup'), body: `<div class="callout err" style="white-space:pre-wrap">${esc(err)}</div>` });
    if (btn?.isConnected) { btn.disabled = false; btn.classList.remove('busy'); }
    return;
  }
  toast(t.inTx
    ? L(`${res.applied} perubahan diterapkan ke transaksi ${e.table} — gunakan Commit / Rollback.`, `${res.applied} change(s) applied in transaction for ${e.table} — use Commit / Rollback.`)
    : L(`${res.applied} perubahan tersimpan ke ${e.table}.`, `${res.applied} change(s) saved to ${e.table}.`), 'ok');
  // Muat ulang hasil dari server agar grid menampilkan data terbaru (pakai sesi transaksi bila sedang terbuka).
  try {
    const r = await api('query_run', { spec: { session: t.inTx ? t.session : 'grid-' + Q_SESSION, conn_id: t.conn, db: t.db || '', sql: x.full_sql, mode: t.inTx ? 'tx' : 'read', max_rows: Number(t.max) || 1000, offset: x.offset || 0, confirmed: false } });
    if (r.results?.[0]) { t.results[idx] = reloadedResult(x, r.results[0]); }
  } catch (err) { fail(L('Data tersimpan, tetapi gagal memuat ulang: ', 'Changes saved, but reload failed: ') + err); }
  t.grid = { ...newGrid(idx), editing: true };
  if (t === qs && t.resTab === idx) qRenderPanel();
}

/* ---------- Query tersimpan & riwayat ---------- */
$('q-side-tabs').addEventListener('click', (e) => {
  const b = e.target.closest('.seg-btn');
  if (!b) return;
  qg.side = b.dataset.qside;
  $$('#q-side-tabs .seg-btn').forEach((x) => x.classList.toggle('active', x === b));
  $('q-history-clear').hidden = qg.side !== 'history';
  $('q-filter').placeholder = qg.side === 'saved' ? L('Cari query tersimpan…', 'Search saved queries…') : L('Cari di riwayat…', 'Search history…');
  qLoadSide().catch(fail);
});
$('q-filter').addEventListener('input', () => qRenderSide());

async function qLoadSide() {
  if (qg.side === 'saved') qg.saved = await api('query_saved_list');
  else qg.history = await api('query_history');
  qRenderSide();
}

function qRenderSide() {
  const qv = $('q-filter').value.toLowerCase();
  const connName = (id) => conns.find((c) => c.id === id)?.name || '';
  if (qg.side === 'saved') {
    const list = qg.saved.filter((x) => !qv || x.name.toLowerCase().includes(qv) || x.sql.toLowerCase().includes(qv));
    $('q-list').innerHTML = list.length ? list.map((x) => `
      <div class="item ${x.id === qs?.id ? 'active' : ''}" data-qid="${esc(x.id)}" title="${esc(x.sql.slice(0, 400))}">
        <span>★</span><div class="grow"><div class="t">${esc(x.name)}</div><div class="s">${esc([connName(x.conn_id), x.db].filter(Boolean).join(' · ') || x.updated)}</div></div>
        <button class="btn icon ghost act" data-qdel="${esc(x.id)}" title="${esc(tt('common.delete', null, 'Hapus'))}">🗑</button>
      </div>`).join('') : `<div class="empty">${qg.saved.length ? esc(tt('common.no_match', null, 'Tidak ada yang cocok.')) : L('Belum ada query tersimpan.<br>Tulis query lalu tekan <b>⌘S</b>.', 'No saved queries yet.<br>Write SQL and press <b>⌘S</b>.')}</div>`;
  } else {
    const list = qg.history.filter((x) => !qv || x.sql.toLowerCase().includes(qv));
    $('q-list').innerHTML = list.length ? list.map((x, i) => `
      <div class="item" data-hist="${qg.history.indexOf(x)}" title="${esc(x.sql.slice(0, 400))}">
        <span class="${x.ok ? 'hist-ok' : 'hist-err'}">${x.ok ? '✓' : '✕'}</span>
        <div class="grow"><div class="s sql">${esc(x.sql.replace(/\s+/g, ' ').slice(0, 70))}</div><div class="s">${esc(x.at.slice(5, 16))} · ${esc(x.mode)} · ${esc(x.summary)}</div></div>
      </div>`).join('') : `<div class="empty">${esc(L('Riwayat kosong.', 'History is empty.'))}</div>`;
  }
}

$('q-list').addEventListener('click', (e) => {
  const del = e.target.closest('[data-qdel]');
  if (del) { e.stopPropagation(); qDelete(del.dataset.qdel).catch(fail); return; }
  const it = e.target.closest('[data-qid]');
  if (it) { qLoadSaved(it.dataset.qid).catch(fail); return; }
  const h = e.target.closest('[data-hist]');
  if (h) qLoadHistory(Number(h.dataset.hist)).catch(fail);
});

async function qLoadSaved(id) {
  const x = qg.saved.find((q) => q.id === id);
  if (!x) return;
  const open = qg.tabs.find((t) => t.id === id);
  if (open) { qActivate(open); return; }
  const t = qTarget();
  t.id = x.id; t.name = x.name; t.base = x.sql;
  t.editor.value = x.sql;
  qOnChange(t);
  qRenderTabs();
  qRenderSide();
  await qSetConnDb(x.conn_id, x.db);
  if (qs === t) t.editor.focus();
}

async function qLoadHistory(i) {
  const x = qg.history[i];
  if (!x) return;
  const t = qTarget();
  t.id = null; t.name = ''; t.base = '';
  t.editor.value = x.sql;
  qOnChange(t);
  await qSetConnDb(x.conn_id, x.db);
  if (qs === t) t.editor.focus();
}

async function qSave(asNew) {
  const t = qs;
  if (!t) return;
  if (!t.editor.value.trim()) return fail(L('Editor kosong — tidak ada yang disimpan.', 'Editor is empty — nothing to save.'));
  let id = asNew ? '' : t.id || '', name = t.name;
  if (!id) {
    const ok = await dialog({
      title: asNew ? L('Simpan sebagai query baru', 'Save as new query') : L('Simpan query', 'Save query'),
      body: `<label>${esc(L('Nama query', 'Query name'))}<input id="qs-name" value="${esc(asNew && t.name ? t.name + L(' (salinan)', ' (copy)') : t.label)}" placeholder="${esc(L('mis. Cek stok minus per gudang', 'e.g. Check negative stock by warehouse'))}"></label>
        <p class="hint">${esc(L('Disimpan di Mac ini beserta koneksi & database yang sedang dipilih.', 'Saved locally on this Mac along with the selected connection & database.'))}</p>`,
      yes: tt('common.save', null, 'Simpan'),
    });
    if (!ok) return;
    name = $('qs-name').value.trim();
    if (!name) return fail(L('Nama query wajib diisi.', 'Query name is required.'));
  }
  if (t === qs) { t.conn = $('q-conn').value; t.db = $('q-db').value; }
  const saved = await api('query_saved_save', { query: { id, name, sql: t.editor.value, conn_id: t.conn, db: t.db } });
  t.id = saved.id; t.name = saved.name; t.base = saved.sql;
  qOnChange(t);
  qRenderTabs();
  if (t === qs) qTitle();
  toast(L(`Query "${saved.name}" tersimpan.`, `Query "${saved.name}" saved.`), 'ok');
  if (qg.side === 'saved') await qLoadSide();
}
function qFormatActive() {
  const ed = qs?.editor;
  if (!ed?.format) return;
  const did = ed.format();
  toast(tt(did ? 'q.formatted' : 'q.format_noop', null, did ? 'SQL dirapikan.' : 'SQL sudah rapi.'), did ? 'ok' : '');
}
$('q-format')?.addEventListener('click', qFormatActive);
$('q-save').onclick = () => qSave(false).catch(fail);
$('q-save-as').onclick = () => qSave(true).catch(fail);
$('q-new').onclick = () => qNewTab();

async function qDelete(id) {
  const x = qg.saved.find((q) => q.id === id);
  if (!x || !(await dialog({ title: L('Hapus query tersimpan?', 'Delete saved query?'), body: `<p>${L(`Query <b>${esc(x.name)}</b> dihapus dari daftar. Database tidak terpengaruh.`, `Query <b>${esc(x.name)}</b> will be removed. Databases are untouched.`)}</p>`, yes: tt('common.delete', null, 'Hapus'), danger: true }))) return;
  await api('query_saved_delete', { id });
  for (const t of qg.tabs.filter((t) => t.id === id)) { t.id = null; t.name = ''; t.base = ''; qOnChange(t); }
  qRenderTabs();
  if (qs) qTitle();
  await qLoadSide();
}
$('q-history-clear').onclick = async () => {
  if (!(await dialog({ title: L('Hapus semua riwayat?', 'Clear all history?'), body: `<p>${esc(L('Riwayat query yang pernah dijalankan dihapus. Query tersimpan tidak terpengaruh.', 'All executed query history will be cleared. Saved queries remain intact.'))}</p>`, yes: L('Hapus riwayat', 'Clear history'), danger: true }))) return;
  await api('query_history_clear').catch(fail);
  await qLoadSide();
};


/* =====================================================================
   Kunci aplikasi & Pengaturan
   ===================================================================== */
let lockState = null, unlockWaiters = [], lastActive = Date.now();

function showLock() {
  if (!$('lock').hidden) return;
  $('lock').hidden = false;
  if (dialogResolve) dialogResolve(false);
  api('lock_status').then((st) => { lockState = st; paintLock(); }).catch(() => paintLock());
}
function paintLock() {
  const st = lockState || { system: 'none', has_password: false };
  const sys = $('lock-system');
  sys.hidden = st.system === 'none';
  sys.textContent = st.system === 'touchid' ? tt('lock.touchid', null, '👆 Buka dengan Touch ID') : L('🔑 Buka dengan password Mac', '🔑 Unlock with Mac password');
  $('lock-pw-wrap').hidden = !st.has_password;
  $('lock-pw-wrap').querySelector('.lock-or').hidden = st.system === 'none';
  $('lock-msg').textContent = '';
  setTimeout(() => (st.system === 'none' ? $('lock-pw') : sys).focus(), 50);
}
function hideLock() {
  $('lock').hidden = true;
  $('lock-pw').value = '';
  lastActive = Date.now();
  const w = unlockWaiters; unlockWaiters = [];
  w.forEach((f) => f());
}
const waitUnlock = () => new Promise((res) => ($('lock').hidden ? res() : unlockWaiters.push(res)));

async function tryUnlock(password) {
  $('lock-msg').textContent = password ? '' : L('Menunggu verifikasi macOS…', 'Waiting for macOS verification…');
  try { lockState = await T.core.invoke('call', { cmd: 'unlock', args: { password } }); hideLock(); }
  catch (e) { $('lock-msg').textContent = String(e); $('lock-pw').select(); }
}
$('lock-system').onclick = (e) => busy(e.currentTarget, () => tryUnlock(null));
$('lock-pw-form').addEventListener('submit', (e) => { e.preventDefault(); if ($('lock-pw').value) busy(e.submitter, () => tryUnlock($('lock-pw').value)); });

async function lockNow() {
  if (!lockState?.enabled) return toast(L('Aktifkan kunci aplikasi di Pengaturan dulu.', 'Enable app lock in Settings first.'));
  try { lockState = await api('lock_now'); showLock(); } catch (e) { fail(e); }
}
$('lock-now').onclick = lockNow;

['mousemove', 'mousedown', 'keydown', 'wheel', 'touchstart'].forEach((ev) => document.addEventListener(ev, () => { lastActive = Date.now(); }, { passive: true }));
setInterval(() => {
  const st = lockState;
  if (!st?.enabled || !st.idle_minutes || !$('lock').hidden) return;
  if (!$('progress').hidden || qs.running) { lastActive = Date.now(); return; }   // jangan kunci di tengah proses
  if (Date.now() - lastActive > st.idle_minutes * 60000) lockNow();
}, 15000);

const methodText = (st) => st.system === 'touchid'
  ? L('👆 Touch ID tersedia — buka kunci dengan sidik jari (atau password Mac).', '👆 Touch ID available — unlock with your fingerprint (or Mac password).')
  : st.system === 'password'
    ? L('🔑 Touch ID belum diatur di Mac ini — buka kunci memakai password login Mac.', '🔑 Touch ID is not set up on this Mac — unlock using your Mac login password.')
    : L('⚠ Autentikasi sistem tidak tersedia — atur password aplikasi untuk memakai kunci.', '⚠ System authentication is unavailable — set an application password to use app lock.');

function renderLtsBanner(st) {
  const srcBadge = st.source === 'bawaan'
    ? `<span class="badge">${L('Bawaan Offline', 'Built-in Offline')}</span>`
    : `<span class="badge ok">${esc(st.source)}</span>`;
  const fetched = st.fetched_at ? ` · ${L('Diunduh', 'Downloaded')} ${esc(st.fetched_at.slice(0, 19).replace('T', ' '))}` : '';
  $('set-lts-status').innerHTML = `
    <div style="margin-bottom:6px">${srcBadge} ${L('Data per', 'Data as of')} <b>${esc(st.data_as_of)}</b>${fetched}</div>
    <div class="muted">${L('Rekomendasi LTS saat ini:', 'Current LTS recommendations:')}
      <b>MariaDB ${esc(st.recommended_mariadb)}</b>${st.recommended_mariadb_eol ? ` (EOL ${esc(st.recommended_mariadb_eol)})` : ''} ·
      <b>MySQL ${esc(st.recommended_mysql)}</b>${st.recommended_mysql_eol ? ` (EOL ${esc(st.recommended_mysql_eol)})` : ''} ·
      <b>PostgreSQL ${esc(st.recommended_postgres)}</b>${st.recommended_postgres_eol ? ` (EOL ${esc(st.recommended_postgres_eol)})` : ''}
    </div>`;
  if ($('set-lts-url')) {
    $('set-lts-url').value = st.source === 'bawaan' ? '' : (st.source_url || '');
  }
  if ($('set-lts-reset')) {
    $('set-lts-reset').disabled = st.source === 'bawaan';
  }
}

async function renderLtsSettings() {
  const st = await api('lifecycle_status');
  renderLtsBanner(st);
}

async function renderSettings() {
  lockState = await api('lock_status');
  const st = lockState;
  $('set-method').textContent = methodText(st);
  $('set-lock-enabled').checked = st.enabled;
  $('set-idle').value = String(st.idle_minutes);
  $('set-pw-status').innerHTML = st.has_password
    ? `<span class="badge ok">${L('TERPASANG', 'CONFIGURED')}</span> ${L('Password aplikasi sudah diatur.', 'Application password is set.')}`
    : `<span class="badge">${L('BELUM DIATUR', 'NOT SET')}</span>`;
  $('set-pw').textContent = st.has_password ? L('Ganti password', 'Change password') : L('Atur password', 'Set password');
  $('set-pw-del').hidden = !st.has_password;
  $('lock-now').hidden = !st.enabled;
  $('set-dir').textContent = (await api('reports_dir')).replace(/[\/\\]reports$/, '');
  await renderLtsSettings().catch((e) => {
    if ($('set-lts-status')) $('set-lts-status').textContent = String(e);
  });
}
/* ------------------------------------------------------------- Pembaruan aplikasi */
const upd = { info: null, busy: false };
function updNotesText(n) { return String(n || '').trim(); }
function paintUpdate() {
  const st = $('set-upd-status'); if (!st) return;
  const i = upd.info;
  $('set-upd-install').hidden = !i;
  $('set-upd-notes').hidden = !(i && updNotesText(i.notes));
  if (i) {
    st.innerHTML = `<span class="badge warn">${L('TERSEDIA', 'AVAILABLE')}</span> ${L('Versi', 'Version')} <b>${esc(i.version)}</b> ${L('siap dipasang.', 'is ready to install.')}`;
    $('set-upd-notes').textContent = updNotesText(i.notes);
  }
}
async function checkUpdate(silent) {
  if (upd.busy) return;
  try {
    upd.info = await T.core.invoke('update_check');
  } catch (e) {
    if (!silent) throw e;
    return;
  }
  paintUpdate();
  if (!upd.info) {
    if (!silent) { $('set-upd-status').innerHTML = `<span class="badge ok">${L('TERBARU', 'UP TO DATE')}</span> ${L('Anda sudah memakai versi terbaru.', 'You are on the latest version.')}`; }
  } else if (silent) {
    toast(L(`Pembaruan TautDB ${upd.info.version} tersedia — Pengaturan → Pembaruan aplikasi.`, `TautDB ${upd.info.version} is available — Settings → App updates.`), 'ok');
  }
}
if ($('set-upd-card')) {
  T.app?.getVersion?.().then((v) => { $('set-upd-ver').textContent = `${L('Versi saat ini', 'Current version')}: ${v}`; }).catch(() => {});
  $('set-upd-auto').checked = ls.get('update.auto', true) !== false;
  $('set-upd-auto').addEventListener('change', (e) => ls.set('update.auto', e.target.checked));
  $('set-upd-check').onclick = () => busy($('set-upd-check'), () => checkUpdate(false));
  $('set-upd-install').onclick = () => busy($('set-upd-install'), async () => {
    if (qg.tabs.some((t) => t.inTx) || ds.dataTx.active) throw new Error(L('Selesaikan transaksi SQL yang terbuka (Commit/Rollback) sebelum memperbarui.', 'Finish open SQL transactions (Commit/Rollback) before updating.'));
    if (!(await dialog({ title: L('Pasang pembaruan?', 'Install update?'), body: L(`TautDB versi ${esc(upd.info.version)} akan diunduh, dipasang, lalu dibuka ulang. Perubahan yang belum disimpan akan hilang.`, `TautDB ${esc(upd.info.version)} will be downloaded, installed and restarted. Unsaved changes will be lost.`), yes: L('Pasang & Restart', 'Install & Restart') }))) return;
    upd.busy = true;
    const prog = $('set-upd-prog'); prog.hidden = false; prog.value = 0;
    const un = await T.event.listen('update_progress', (ev) => {
      const p = ev.payload; if (p.total) prog.value = Math.min(100, Math.round((p.downloaded / p.total) * 100));
    });
    try { await T.core.invoke('update_install'); }
    finally { un(); upd.busy = false; prog.hidden = true; }
  });
  // Cek senyap beberapa detik setelah dibuka (dilewati bila dimatikan atau terkunci).
  setTimeout(() => { if (ls.get('update.auto', true) !== false && !lockState?.locked) checkUpdate(true); }, 8000);
}
if ($('set-lts-refresh')) {
  $('set-lts-refresh').onclick = () => busy($('set-lts-refresh'), async () => {
    const url = $('set-lts-url').value.trim() || null;
    const st = await api('lifecycle_refresh', { url });
    renderLtsBanner(st);
    toast(L(`Katalog versi LTS diperbarui (${st.source}).`, `LTS version catalog updated (${st.source}).`), 'ok');
  });
}
if ($('set-lts-reset')) {
  $('set-lts-reset').onclick = () => busy($('set-lts-reset'), async () => {
    const st = await api('lifecycle_reset');
    renderLtsBanner(st);
    toast(L('Katalog LTS dikembalikan ke data bawaan aplikasi.', 'LTS catalog restored to built-in data.'), 'ok');
  });
}
$('set-suggest').checked = ls.get('ed.suggest', true) !== false;
$('set-suggest').addEventListener('change', (e) => { ls.set('ed.suggest', e.target.checked); toast(e.target.checked ? L('Saran otomatis aktif.', 'Auto-complete enabled.') : L('Saran otomatis nonaktif — buka manual dengan ⌃Space / ⌥Esc.', 'Auto-complete disabled — trigger manually with ⌃Space / ⌥Esc.')); });

async function askPassword(title, reasonHtml) {
  const ok = await dialog({ title, body: `${reasonHtml}<label>${L('Password aplikasi', 'Application password')}<input type="password" id="ap-cur" autocomplete="off"></label>`, yes: L('Lanjutkan', 'Continue') });
  return ok ? $('ap-cur').value : undefined;
}

$('set-lock-enabled').addEventListener('change', async (e) => {
  const enabled = e.target.checked;
  let password = null;
  if (!enabled && lockState.system === 'none') {
    password = await askPassword(L('Nonaktifkan kunci', 'Disable lock'), L('<p>Masukkan password aplikasi untuk menonaktifkan kunci.</p>', '<p>Enter the application password to disable the lock.</p>'));
    if (password === undefined) { e.target.checked = true; return; }
  }
  try {
    lockState = await api('lock_configure', { enabled, idleMinutes: Number($('set-idle').value), password });
    toast(enabled ? L('Kunci aplikasi aktif.', 'App lock enabled.') : L('Kunci aplikasi dinonaktifkan.', 'App lock disabled.'), 'ok');
  } catch (err) { fail(err); }
  renderSettings().catch(fail);
});
$('set-idle').addEventListener('change', async () => {
  try { lockState = await api('lock_configure', { enabled: lockState.enabled, idleMinutes: Number($('set-idle').value), password: null }); toast(L('Waktu kunci otomatis disimpan.', 'Auto-lock timeout saved.')); }
  catch (err) { fail(err); }
  renderSettings().catch(fail);
});
$('set-pw').onclick = async () => {
  const has = lockState?.has_password;
  const ok = await dialog({
    title: has ? L('Ganti password aplikasi', 'Change application password') : L('Atur password aplikasi', 'Set application password'),
    body: `${has ? `<label>${L('Password saat ini', 'Current password')} <span class="hint">${lockState.system !== 'none' ? L('— kosongkan untuk verifikasi dengan Touch ID / password Mac', '— leave blank to verify with Touch ID / Mac password') : ''}</span><input type="password" id="ap-cur" autocomplete="off"></label>` : ''}
      <label>${L('Password baru', 'New password')} <span class="hint">${L('(min. 8 karakter)', '(min. 8 characters)')}</span><input type="password" id="ap-new" autocomplete="new-password"></label>
      <label>${L('Ulangi password baru', 'Confirm new password')}<input type="password" id="ap-new2" autocomplete="new-password"></label>`,
    yes: L('Simpan', 'Save'),
  });
  if (!ok) return;
  const nw = $('ap-new').value, nw2 = $('ap-new2').value, cur = has ? $('ap-cur').value : null;
  if (nw.length < 8) return fail(L('Password minimal 8 karakter.', 'Password must be at least 8 characters.'));
  if (nw !== nw2) return fail(L('Ulangan password tidak sama.', 'Passwords do not match.'));
  try { lockState = await api('lock_set_password', { newPassword: nw, current: cur || null }); toast(L('Password aplikasi disimpan.', 'Application password saved.'), 'ok'); }
  catch (err) { fail(err); }
  renderSettings().catch(fail);
};
$('set-pw-del').onclick = async () => {
  let cur = null;
  if (lockState.system === 'none') { cur = await askPassword(L('Hapus password aplikasi', 'Remove application password'), L('<p>Masukkan password aplikasi saat ini.</p>', '<p>Enter your current application password.</p>')); if (cur === undefined) return; }
  else if (!(await dialog({ title: L('Hapus password aplikasi?', 'Remove application password?'), body: L('<p>Anda akan diminta verifikasi Touch ID / password Mac.</p>', '<p>You will be prompted for Touch ID / Mac password verification.</p>'), yes: L('Hapus', 'Remove'), danger: true }))) return;
  try { lockState = await api('lock_set_password', { newPassword: null, current: cur }); toast(L('Password aplikasi dihapus.', 'Application password removed.'), 'ok'); }
  catch (err) { fail(err); }
  renderSettings().catch(fail);
};


/* =====================================================================
   Tema: terang / gelap / ikuti sistem
   ===================================================================== */
const THEMES = ['light', 'dark', 'system'];
const THEME_LABEL_KEYS = { light: 'theme.light', dark: 'theme.dark', system: 'theme.system' };
const darkQuery = window.matchMedia('(prefers-color-scheme: dark)');

function applyTheme(t, { save = true } = {}) {
  if (!THEMES.includes(t)) t = 'system';
  const root = document.documentElement;
  if (t === 'system') root.removeAttribute('data-theme'); else root.setAttribute('data-theme', t);
  if (save) ls.set('theme', t);
  $$('[data-theme-set]').forEach((b) => b.classList.toggle('active', b.dataset.themeSet === t));
  const now = t === 'system'
    ? tt(darkQuery.matches ? 'theme.dark' : 'theme.light', null, darkQuery.matches ? 'gelap' : 'terang').toLowerCase()
    : tt(THEME_LABEL_KEYS[t], null, t).toLowerCase();
  if ($('theme-hint')) $('theme-hint').textContent = t === 'system'
    ? tt('theme.hint_sys', { now }, `Mengikuti pengaturan macOS — saat ini ${now}.`)
    : tt('theme.hint_fixed', { now }, `Selalu ${now}.`);
  // Samakan title bar jendela macOS (null = ikuti sistem).
  try { T.window?.getCurrentWindow?.().setTheme(t === 'system' ? null : t); } catch { /* abaikan */ }
}
const currentTheme = () => ls.get('theme', 'system');
document.addEventListener('click', (e) => {
  const b = e.target.closest('[data-theme-set]');
  if (b) {
    applyTheme(b.dataset.themeSet);
    const lbl = tt(THEME_LABEL_KEYS[b.dataset.themeSet], null, b.dataset.themeSet);
    toast(tt('theme.toast', { label: lbl }, `Tema: ${lbl}.`));
    return;
  }
  const lb = e.target.closest('[data-lang-set]');
  if (lb && typeof window.applyLang === 'function') {
    window.applyLang(lb.dataset.langSet, true);
    toast(tt('lang.switched', null, 'Language updated.'));
  }
});
document.addEventListener('keydown', (e) => {
  if (isMod(e) && e.shiftKey && e.key.toLowerCase() === 't' && $('lock').hidden) {
    e.preventDefault();
    const next = THEMES[(THEMES.indexOf(currentTheme()) + 1) % THEMES.length];
    applyTheme(next);
    const lbl = tt(THEME_LABEL_KEYS[next], null, next);
    toast(tt('theme.toast', { label: lbl }, `Tema: ${lbl}.`));
  }
});
darkQuery.addEventListener('change', () => { if (currentTheme() === 'system') applyTheme('system', { save: false }); });
applyTheme(currentTheme(), { save: false });

window.onLangChange = (lang) => {
  // Pesan dari backend (temuan, ringkasan verifikasi, alasan read-only) ikut bahasa UI.
  // Juga terpanggil saat init lewat applyLang().
  api('set_lang', { lang }).catch(() => {});
  applyTheme(currentTheme(), { save: false });
  syncSshUi();
  tlsHint();
  renderConnList();
  fillConnSelects();
  renderEnvIndicators();
  $$('select.combo').forEach(syncCombo);
  $$('.cl-head').forEach((h) => h.parentElement?._cl?.refresh?.());
  dsRenderDbs();
  dsRenderTables();
  if (ds.db) dsKindCounts();
  qRenderTabs();
  qRenderSide();
  if (typeof renderHelpLang === 'function') renderHelpLang(lang);
  if (!$('conn-form')?.id?.value && $('conn-form-title')) $('conn-form-title').textContent = tt('conn.form_new', null, 'Koneksi Baru');
  if (currentView === 'home') renderHome().catch(() => {});
  else if (currentView === 'designer') {
    if (ds.obj) dsRenderObj();
    else if (ds.tab === 'data' && ds.dataPage && ds.dataCtx?.stillHere?.()) dsPaintDataView();
    else if (ds.table && ds.tab !== 'data') dsRender();
  } else if (currentView === 'transfer') {
    trRenderSticky();
    renderMapping();
  } else if (currentView === 'maps') {
    renderMapList();
    renderMapView();
  } else if (currentView === 'pipeline') {
    plRenderList();
    plRenderEditor();
  } else if (currentView === 'multi') {
    dtRender();
  } else if (currentView === 'reports') {
    renderReportList();
  } else if (currentView === 'settings') {
    renderSettings().catch(() => {});
  } else if (currentView === 'diff' && diffState.report) {
    diffRenderResult();
  } else if (currentView === 'monitor' && monState.snapshot) {
    monRender();
  } else if (currentView === 'tabular' && tabState.preview) {
    tabularRenderImportMap();
  }
  if ($('cmdk') && !$('cmdk').hidden) cmdkRender();
};

/* ------------------------------------------------------------- Panduan */
let renderHelpLang = null;
(function initHelp() {
  const HELP_ID_HTML = $('help-body').innerHTML;
  const filterHelp = () => {
    const qv = $('help-search').value.toLowerCase().trim();
    $$('#help-body section').forEach((s) => (s.hidden = qv && !s.textContent.toLowerCase().includes(qv)));
    $$('#help-toc a').forEach((a) => {
      const sec = document.querySelector(`#help-body section[data-help="${a.dataset.sec}"]`);
      if (sec) a.hidden = sec.hidden;
    });
  };
  renderHelpLang = (lang) => {
    const body = $('help-body');
    if (!body) return;
    body.innerHTML = K(lang === 'en' && window.HELP_EN_HTML ? window.HELP_EN_HTML : HELP_ID_HTML);
    window.adaptPlatformDom?.(body);
    const sections = $$('#help-body section');
    $('help-toc').innerHTML = sections.map((s) => `<a data-sec="${s.dataset.help}">${esc(s.querySelector('h2').textContent)}</a>`).join('');
    $$('#help-toc a').forEach((a) => (a.onclick = () => gotoHelp(a.dataset.sec)));
    filterHelp();
  };
  renderHelpLang(typeof window.currentLang === 'function' ? window.currentLang() : 'id');
  $('help-search').addEventListener('input', filterHelp);
  $('main').addEventListener('scroll', () => {
    if (currentView !== 'help') return;
    const sections = $$('#help-body section');
    let cur = sections[0]?.dataset.help;
    for (const s of sections) if (!s.hidden && s.getBoundingClientRect().top < 140) cur = s.dataset.help;
    $$('#help-toc a').forEach((a) => a.classList.toggle('active', a.dataset.sec === cur));
  }, { passive: true });
})();

/* ------------------------------------------------------------- Resizable Explorer */
(function initExplorerResizer() {
  const MIN_W = 210, MAX_W = 480, DEF_W = 272;
  const applyW = (w, save = false) => {
    const clamped = Math.min(MAX_W, Math.max(MIN_W, Math.round(Number(w) || DEF_W)));
    document.documentElement.style.setProperty('--explorer-w', clamped + 'px');
    if (save) ls.set('explorer.width', clamped);
    return clamped;
  };
  applyW(ls.get('explorer.width', DEF_W), false);
  const resizer = $('explorer-resizer');
  const app = document.querySelector('.app');
  if (!resizer || !app) return;
  let dragging = false, lastW = DEF_W;
  resizer.addEventListener('mousedown', (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    dragging = true;
    resizer.classList.add('dragging');
    app.classList.add('resizing');
  });
  document.addEventListener('mousemove', (e) => {
    if (!dragging) return;
    lastW = applyW(e.clientX, false);
  });
  document.addEventListener('mouseup', () => {
    if (!dragging) return;
    dragging = false;
    resizer.classList.remove('dragging');
    app.classList.remove('resizing');
    ls.set('explorer.width', lastW);
  });
  resizer.addEventListener('dblclick', () => { lastW = applyW(DEF_W, true); });
})();

/* ------------------------------------------------------------- Context Menu Explorer */
let ctxActions = [];
function closeCtxMenu() {
  const m = $('ctx-menu');
  if (!m || m.hidden) return;
  m.hidden = true;
  m.innerHTML = '';
  ctxActions = [];
}
function openCtxMenu(x, y, header, items) {
  const m = $('ctx-menu');
  if (!m) return;
  ctxActions = [];
  const html = [header ? `<div class="ctx-head">${esc(header)}</div>` : ''];
  for (const it of items) {
    if (it === '-') { html.push('<div class="ctx-sep" role="separator"></div>'); continue; }
    if (it.html) { html.push(it.html); continue; }
    const idx = ctxActions.length;
    ctxActions.push(it.run);
    html.push(`<button class="ctx-item ${it.danger ? 'danger' : ''}" type="button" role="menuitem" data-ctx-i="${idx}">${esc(it.label)}</button>`);
  }
  m.innerHTML = html.join('');
  m.hidden = false;
  m.style.left = '0px';
  m.style.top = '0px';
  const r = m.getBoundingClientRect();
  m.style.left = `${Math.max(6, Math.min(x, window.innerWidth - r.width - 8))}px`;
  m.style.top = `${Math.max(6, Math.min(y, window.innerHeight - r.height - 8))}px`;
}
$('ctx-menu').addEventListener('click', (e) => {
  const gsw = e.target.closest('[data-ctx-grp-color]');
  if (gsw) {
    const gName = gsw.dataset.ctxGrpName, color = gsw.dataset.ctxGrpColor || '';
    closeCtxMenu();
    setGroupColor(gName, color);
    return;
  }
  const sw = e.target.closest('[data-ctx-color]');
  if (sw) {
    const connId = sw.dataset.ctxConn, color = sw.dataset.ctxColor || '';
    closeCtxMenu();
    quickUpdateConn(connId, { color }, tt('conn.color_updated')).catch(fail);
    return;
  }
  const b = e.target.closest('[data-ctx-i]');
  if (!b) return;
  const fn = ctxActions[Number(b.dataset.ctxI)];
  closeCtxMenu();
  if (fn) Promise.resolve().then(fn).catch(fail);
});
$('ctx-menu').addEventListener('keydown', (e) => {
  const items = $$('.ctx-item', $('ctx-menu'));
  if (!items.length) return;
  const i = items.indexOf(document.activeElement);
  if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
    e.preventDefault();
    items[(i + (e.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length].focus();
  }
});
document.addEventListener('click', (e) => { if (!e.target.closest('#ctx-menu')) closeCtxMenu(); });
window.addEventListener('scroll', closeCtxMenu, true);
window.addEventListener('resize', closeCtxMenu);

function copyText(text, msg) {
  if (!navigator.clipboard) return fail(L('Clipboard tidak tersedia.', 'Clipboard is unavailable.'));
  navigator.clipboard.writeText(text).then(() => toast(msg, 'ok'), () => fail(L('Gagal menyalin ke clipboard.', 'Failed to copy to clipboard.')));
}

async function dumpOpenDb(connId, dbName) {
  await go('dump');
  dumpSetMode('export');
  if (connId && [...$('dump-ex-conn').options].some((o) => o.value === connId)) {
    $('dump-ex-conn').value = connId;
    syncCombo($('dump-ex-conn'));
  }
  await fillDbSelect($('dump-ex-conn'), $('dump-ex-db'));
  if (dbName && [...$('dump-ex-db').options].some((o) => o.value === dbName)) {
    $('dump-ex-db').value = dbName;
    syncCombo($('dump-ex-db'));
  }
  await dumpExDbChanged();
}

$('ds-tables').addEventListener('contextmenu', (e) => {
  const it = e.target.closest('[data-table]');
  if (!it || !ds.conn || !ds.db) return;
  e.preventDefault();
  const t = it.dataset.table;
  const mysql = hasDesigner(connById(ds.conn));
  const items = [
    { label: L('Buka Struktur', 'Open Structure'), run: () => { ds.tab = 'cols'; return dsOpenTable(t); } },
    { label: L('Lihat Data', 'View Data'), run: () => { ds.tab = 'data'; return dsOpenTable(t); } },
    { label: L('Lihat DDL', 'View DDL'), run: () => { ds.tab = 'ddl'; return dsOpenTable(t); } },
    { label: L('Buka di SQL Query (SELECT 100)', 'Open in SQL Query (SELECT 100)'), run: () => qOpenWith(ds.conn, ds.db, `SELECT * FROM ${qidFor(t, ds.conn)} LIMIT 100;`) },
    { label: L('Lihat di Diagram ERD', 'Show in ERD Diagram'), run: () => erdOpen(ds.conn, ds.db, t) },
    '-',
    { label: L('Jadikan Sumber Transfer Kustom', 'Set as Custom Transfer Source'), run: async () => { await go('transfer'); await trSelectSide('src', ds.conn, ds.db, t); await trLoadCols(); } },
    { label: L('Jadikan Tujuan Transfer Kustom', 'Set as Custom Transfer Target'), run: async () => { await go('transfer'); await trSelectSide('tgt', ds.conn, ds.db, t); await trLoadCols(); } },
    { label: L('Export CSV / Excel (.xlsx)…', 'Export CSV / Excel (.xlsx)…'), run: () => tabularOpenExport(ds.conn, ds.db, t) },
    { label: L('Salin Nama Tabel', 'Copy Table Name'), run: () => copyText(t, L(`Disalin: ${t}`, `Copied: ${t}`)) },
    ...(mysql ? ['-', { label: L('Hapus Tabel…', 'Drop Table…'), danger: true, run: () => dsDropTableNamed(t) }] : []),
  ];
  openCtxMenu(e.clientX, e.clientY, `${ds.db}.${t}`, items);
});

$('ds-dbs').addEventListener('contextmenu', (e) => {
  const it = e.target.closest('[data-db]');
  if (!it || !ds.conn) return;
  e.preventDefault();
  const db = it.dataset.db;
  const mysql = isMysqlFamily(connById(ds.conn));
  const pgx = isPgConn(connById(ds.conn));
  const items = [
    { label: L('Buka', 'Open'), run: () => dsSelectDb(db) },
    { label: L('Buka di SQL Query', 'Open in SQL Query'), run: async () => { await go('query'); await qSetConnDb(ds.conn, db); } },
    { label: L('Lihat Diagram ERD', 'View ERD Diagram'), run: () => erdOpen(ds.conn, db) },
    ...(mysql || pgx ? [
      { label: L('Cari di Database ini…', 'Find in this Database…'), run: () => findOpenDb(ds.conn, db) },
      { label: L('Monitor Server…', 'Server Monitor…'), run: () => monOpenConn(ds.conn) },
      { label: L('Bandingkan Skema…', 'Compare Schema…'), run: () => diffOpenSrc(ds.conn, db) },
      { label: pgx ? L('Export Schema (.sql)…', 'Export Schema (.sql)…') : L('Export Database (.sql)…', 'Export Database (.sql)…'), run: () => dumpOpenDb(ds.conn, db) },
    ] : []),
    { label: L('Salin Nama', 'Copy Name'), run: () => copyText(db, L(`Disalin: ${db}`, `Copied: ${db}`)) },
    ...(mysql || pgx ? ['-', { label: pgx ? L('Hapus Schema…', 'Drop Schema…') : L('Hapus Database…', 'Drop Database…'), danger: true, run: () => dsDropDb(db) }] : []),
  ];
  openCtxMenu(e.clientX, e.clientY, db, items);
});

/* ------------------------------------------------------------- Command Palette (⌘K) */
const getCmdkViews = () => [
  ['home', L('Beranda', 'Home'), L('Ringkasan alur & aktivitas', 'Workflow & activity overview'), '⌘1'],
  ['conn', L('Koneksi Database', 'Database Connections'), L('Kelola koneksi & cek status server', 'Manage connections & check server status'), '⌘2'],
  ['designer', L('DB Designer', 'DB Designer'), L('Edit struktur tabel, index, FK, & data', 'Edit table structure, indexes, FKs & data'), '⌘3'],
  ['query', L('SQL Query', 'SQL Query'), L('Editor SQL multi-tab, transaksi, grid edit', 'Multi-tab SQL editor, transactions & grid editing'), '⌘4'],
  ['audit', L('Audit Upgrade', 'Upgrade Audit'), L('Cek kesiapan server sebelum upgrade', 'Check server readiness before upgrading'), '⌘5'],
  ['clone', L('Clone Database', 'Clone Database'), L('Salin penuh database ke server tujuan', 'Copy entire database to target server'), '⌘6'],
  ['merge', L('Gabung Database', 'Merge Databases'), L('Konsolidasi multi-database dengan prefix', 'Consolidate multiple databases with prefixes'), ''],
  ['transfer', L('Transfer Kustom', 'Custom Transfer'), L('Pemetaan kolom, ekspresi SQL & validasi', 'Column mapping, SQL expressions & validation'), '⌘7'],
  ['multi', L('Data Transfer', 'Data Transfer'), L('Pindahkan banyak tabel sekaligus ke tabel yang sudah ada', 'Move many tables at once into existing tables'), ''],
  ['maps', L('Pemetaan Tersimpan', 'Saved Maps'), L('Daftar konfigurasi transfer yang disimpan', 'List of saved transfer configurations'), ''],
  ['pipeline', L('Batch Pipeline', 'Batch Pipeline'), L('Jalankan banyak pemetaan tersimpan berurutan', 'Run multiple saved mappings sequentially'), ''],
  ['dump', L('Export / Import Database', 'Export / Import Database'), L('Cadangkan & muat file .sql / .sql.gz', 'Back up & load .sql / .sql.gz files'), ''],
  ['find', L('Cari di Database', 'Find in Database'), L('Cari teks/kolom lintas tabel dalam 1 database', 'Search text/columns across tables in one database'), ''],
  ['erd', L('Diagram ERD', 'ERD Diagram'), L('Pratinjau tabel & relasi foreign key satu database', 'Preview tables & foreign key relations of a database'), ''],
  ['tabular', L('Export / Import CSV & Excel', 'Export / Import CSV & Excel'), L('Ekspor & impor file .csv dan .xlsx', 'Export & import .csv and .xlsx files'), ''],
  ['diff', L('Bandingkan Skema', 'Compare Schema'), L('Structure Sync: bandingkan & sinkronkan DDL antar database', 'Structure Sync: compare & synchronize DDL between databases'), ''],
  ['monitor', L('Monitor Server', 'Server Monitor'), L('Lihat proses aktif (SHOW PROCESSLIST) & hentikan query lambat', 'View active processes (SHOW PROCESSLIST) & stop slow queries'), ''],
  ['reports', L('Laporan', 'Reports'), L('Riwayat hasil audit, clone & transfer', 'History of audit, clone & transfer results'), '⌘8'],
  ['settings', L('Pengaturan', 'Settings'), L('Tema, kunci aplikasi & folder data', 'Theme, app lock & data folder'), '⌘,'],
  ['help', L('Panduan', 'Guide'), L('Dokumentasi & pintasan keyboard', 'Documentation & keyboard shortcuts'), '⌘9'],
];
let cmdkItems = [], cmdkHl = 0, cmdkPrevFocus = null;

function cmdkBuildItems(query) {
  const qv = query.toLowerCase().trim();
  const out = [];
  for (const [view, title, sub, kbd] of getCmdkViews()) {
    if (!qv || title.toLowerCase().includes(qv) || sub.toLowerCase().includes(qv) || view.includes(qv)) {
      out.push({ group: L('Menu', 'Views'), icon: `ico-${view === 'tabular' ? 'sheet' : view}`, title, sub, kbd: K(kbd), run: () => go(view) });
    }
  }
  if (ds.conn && ds.db) {
    const tbls = (cache.tables[ds.conn + '|' + ds.db] || []).filter((t) => t.table_type === 'BASE TABLE');
    const matched = tbls.filter((t) => !qv || t.name.toLowerCase().includes(qv)).slice(0, 60);
    for (const t of matched) {
      out.push({
        group: L(`Tabel di ${ds.db}`, `Tables in ${ds.db}`),
        icon: 'ico-table',
        title: t.name,
        sub: `${t.engine || ''} · ~${fmt(t.rows_estimate)} ${L('baris', 'rows')}`,
        kbd: '',
        run: (shift) => { ds.tab = shift ? 'data' : 'cols'; return dsOpenTable(t.name); },
      });
    }
  }
  for (const c of conns) {
    const isSq = connEngine(c) === 'sqlite';
    const lbl = `${c.name} ${c.group || ''} ${c.tag || ''} ${ENGINE_LABEL[connEngine(c)] || ''} ${c.host}${isSq ? '' : ':' + c.port} ${c.default_db || ''}`;
    if (!qv || lbl.toLowerCase().includes(qv)) {
      const meta = [ENGINE_LABEL[connEngine(c)] || 'MariaDB', isSq ? c.host : `${c.user}@${c.host}:${c.port}`];
      if (c.group) meta.push(c.group);
      if (c.tag) meta.push(c.tag);
      if (c.env) meta.push(envLabel(c.env));
      if (c.read_only) meta.push('🔒 RO');
      if (c.ssh_enabled && c.ssh_host) meta.push(`🔐 SSH ${c.ssh_host}`);
      out.push({
        group: tt('nav.conn', null, 'Koneksi'),
        icon: 'ico-conn',
        title: c.name,
        sub: meta.join(' · '),
        kbd: '',
        run: async (shift) => {
          if (shift && $('ds-conn')) {
            $('ds-conn').value = c.id;
            syncCombo($('ds-conn'));
            await dsConnChanged();
          } else {
            await go('conn');
            editConn(c.id);
          }
        },
      });
    }
  }
  for (const m of tr.saved) {
    const hay = `${m.name} ${m.src_table} ${m.tgt_table}`;
    if (!qv || hay.toLowerCase().includes(qv)) {
      out.push({
        group: tt('nav.maps', null, 'Pemetaan Tersimpan'),
        icon: 'ico-maps',
        title: m.name,
        sub: `${m.src_table || '?'} → ${m.tgt_table || '?'} · ${fmt((m.mappings || []).length)} ${L('kolom', 'columns')}`,
        kbd: '',
        run: async () => { await go('transfer'); await trOpenSaved(m.id); },
      });
    }
  }
  for (const p of pl.list) {
    const hay = `${p.name} ${p.description || ''}`;
    if (!qv || hay.toLowerCase().includes(qv)) {
      out.push({
        group: tt('nav.pipeline', null, 'Batch Pipeline'),
        icon: 'ico-pipeline',
        title: p.name,
        sub: `${fmt((p.steps || []).filter((s) => s.enabled).length)} ${L('langkah aktif', 'active steps')}`,
        kbd: '',
        run: async () => { await go('pipeline'); plSelect(p.id); },
      });
    }
  }
  return out;
}

function cmdkRender() {
  cmdkItems = cmdkBuildItems($('cmdk-input').value);
  if (cmdkHl >= cmdkItems.length) cmdkHl = Math.max(0, cmdkItems.length - 1);
  const list = $('cmdk-list');
  if (!cmdkItems.length) {
    list.innerHTML = `<div class="empty">${L('Tidak ada item yang cocok.', 'No matching items.')}</div>`;
    return;
  }
  let html = '', curGroup = null;
  cmdkItems.forEach((it, idx) => {
    if (it.group !== curGroup) {
      curGroup = it.group;
      html += `<div class="cmdk-group">${esc(curGroup)}</div>`;
    }
    html += `<div class="cmdk-item ${idx === cmdkHl ? 'hl' : ''}" role="option" aria-selected="${idx === cmdkHl}" data-cmdk-i="${idx}">
      <svg class="ico-svg" aria-hidden="true"><use href="#${esc(it.icon)}"/></svg>
      <div class="grow"><div class="t">${esc(it.title)}</div>${it.sub ? `<div class="s">${esc(it.sub)}</div>` : ''}</div>
      ${it.kbd ? `<kbd>${esc(it.kbd)}</kbd>` : ''}
    </div>`;
  });
  list.innerHTML = html;
  list.querySelector('.cmdk-item.hl')?.scrollIntoView({ block: 'nearest' });
}

function cmdkOpen() {
  closeCtxMenu();
  cmdkPrevFocus = document.activeElement;
  cmdkHl = 0;
  $('cmdk-input').value = '';
  $('cmdk').hidden = false;
  cmdkRender();
  setTimeout(() => $('cmdk-input').focus(), 0);
}

function cmdkClose() {
  const el = $('cmdk');
  if (!el || el.hidden) return;
  el.hidden = true;
  if (cmdkPrevFocus && cmdkPrevFocus.isConnected && typeof cmdkPrevFocus.focus === 'function') cmdkPrevFocus.focus();
  cmdkPrevFocus = null;
}

function cmdkRun(idx, shift = false) {
  const it = cmdkItems[idx];
  if (!it) return;
  cmdkClose();
  Promise.resolve().then(() => it.run(shift)).catch(fail);
}

$('cmd-open')?.addEventListener('click', cmdkOpen);
$('cmdk').addEventListener('click', (e) => { if (e.target === $('cmdk')) cmdkClose(); });
$('cmdk-input').addEventListener('input', () => { cmdkHl = 0; cmdkRender(); });
$('cmdk-input').addEventListener('keydown', (e) => {
  if (!cmdkItems.length) return;
  if (e.key === 'ArrowDown') { e.preventDefault(); cmdkHl = (cmdkHl + 1) % cmdkItems.length; cmdkRender(); }
  else if (e.key === 'ArrowUp') { e.preventDefault(); cmdkHl = (cmdkHl - 1 + cmdkItems.length) % cmdkItems.length; cmdkRender(); }
  else if (e.key === 'Enter') { e.preventDefault(); cmdkRun(cmdkHl, e.shiftKey); }
});
$('cmdk-list').addEventListener('mousemove', (e) => {
  const it = e.target.closest('[data-cmdk-i]');
  if (!it) return;
  const i = Number(it.dataset.cmdkI);
  if (i !== cmdkHl) {
    cmdkHl = i;
    $$('.cmdk-item', $('cmdk-list')).forEach((el, k) => el.classList.toggle('hl', k === cmdkHl));
  }
});
$('cmdk-list').addEventListener('click', (e) => {
  const it = e.target.closest('[data-cmdk-i]');
  if (it) cmdkRun(Number(it.dataset.cmdkI), e.shiftKey);
});

/* ------------------------------------------------------------- Cari di Database */
let findLastReport = null;

async function findLoadTables() {
  const c = $('find-conn').value, d = $('find-db').value, box = $('find-tables');
  if (!c || !d) { box.innerHTML = `<div class="muted small pad">${L('Pilih database dulu.', 'Select a database first.')}</div>`; return; }
  box.innerHTML = `<div class="muted small pad">${L('Memuat tabel…', 'Loading tables…')}</div>`;
  const tbls = (await getTables(c, d)).filter((t) => t.table_type === 'BASE TABLE');
  checklist(box, tbls.map((t) => ({ value: t.name, label: t.name, hint: fmt(t.rows_estimate) })), { placeholder: L('Cari nama tabel…', 'Search table name…') });
}

async function findEnter() {
  if (!$('find-conn').value && conns.length) {
    const pref = ds.conn || conns[0].id;
    $('find-conn').value = pref;
    syncCombo($('find-conn'));
    await fillDbSelect($('find-conn'), $('find-db'));
    if (ds.db && [...$('find-db').options].some((o) => o.value === ds.db)) {
      $('find-db').value = ds.db;
      syncCombo($('find-db'));
    }
    await findLoadTables();
  } else if ($('find-conn').value && !$('find-db').options.length) {
    await fillDbSelect($('find-conn'), $('find-db'));
    await findLoadTables();
  }
}

async function findOpenDb(connId, dbName) {
  await go('find');
  if (connId && [...$('find-conn').options].some((o) => o.value === connId)) {
    $('find-conn').value = connId;
    syncCombo($('find-conn'));
  }
  await fillDbSelect($('find-conn'), $('find-db'));
  if (dbName && [...$('find-db').options].some((o) => o.value === dbName)) {
    $('find-db').value = dbName;
    syncCombo($('find-db'));
  }
  await findLoadTables();
  setTimeout(() => $('find-q').focus(), 20);
}

$('find-conn').addEventListener('change', safe(async () => { await fillDbSelect($('find-conn'), $('find-db')); await findLoadTables(); }));
$('find-db').addEventListener('change', safe(findLoadTables));
$('find-q').addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.preventDefault(); $('find-run').click(); } });
$('find-run').onclick = () => busy($('find-run'), async () => {
  const conn_id = $('find-conn').value, db_name = $('find-db').value, query = $('find-q').value.trim();
  if (!conn_id || !db_name) throw L('Pilih koneksi dan database terlebih dahulu.', 'Select a connection and database first.');
  if (!query) throw L('Masukkan kata kunci pencarian.', 'Enter a search keyword.');
  const req = {
    conn_id, db_name, query,
    scope: $('find-scope').value,
    tables: $('find-tables')._cl?.values() || [],
    case_sensitive: $('find-case').checked,
    exact: $('find-exact').checked,
    max_per_table: 20, max_total: 200,
  };
  showProgress(L('Mencari di database…', 'Searching database…'), `${db_name} · "${query}"`);
  let r;
  try { r = await api('find_in_db', { req }); }
  finally { hideProgress(); }
  findLastReport = { conn_id, db_name, r };
  const total = r.schema_hits.length + r.data_hits.length;
  const schemaRows = r.schema_hits.map((h) => `<tr>
    <td><span class="badge">${esc(h.kind)}</span></td>
    <td class="mono">${esc(h.table || '—')}</td>
    <td class="mono">${esc(h.name)}</td>
    <td class="small muted">${esc(h.detail)}</td>
    <td class="act">${h.table && (h.kind === 'TABLE' || h.kind === 'COLUMN') ? `<button class="btn small" type="button" data-fschema="${esc(h.table)}">${L('Buka Tabel →', 'Open Table →')}</button>` : ''}</td>
  </tr>`).join('');
  const dataRows = r.data_hits.map((h, i) => `<tr>
    <td class="mono">${esc(h.table)}</td>
    <td><div class="find-hit-cols">${h.matched_cols.map((c) => `<span class="badge acc">${esc(c)}</span>`).join('')}</div></td>
    <td class="small mono">${esc(h.preview)}</td>
    <td class="act"><button class="btn small" type="button" data-fdata="${i}">${L('Lihat Data →', 'View Data →')}</button></td>
  </tr>`).join('');
  $('find-result').innerHTML = `
    <div class="card">
      <div class="verdict ${r.cancelled ? 'warn' : total ? 'ok' : 'warn'}">
        <div class="big">${r.cancelled ? L('Pencarian dibatalkan', 'Search cancelled') : L(`${fmt(total)} temuan di ${esc(r.db_name)}`, `${fmt(total)} matches in ${esc(r.db_name)}`)}</div>
        <div class="detail">${fmt(r.schema_hits.length)} ${L('skema', 'schema')} · ${fmt(r.data_hits.length)} ${L('baris data', 'data rows')} (${fmt(r.tables_scanned)}/${fmt(r.total_tables)} ${L('tabel dipindai', 'tables scanned')} · ${dur(r.duration_ms)})${r.truncated ? ` · ${L('dibatasi maks hasil', 'max results reached')}` : ''}</div>
      </div>
      ${r.schema_hits.length ? `<h3>${L('Temuan Skema', 'Schema Matches')} (${fmt(r.schema_hits.length)})</h3>
      <div class="table-wrap" style="max-height:280px"><table>
        <thead><tr><th>${L('Jenis', 'Type')}</th><th>${L('Tabel', 'Table')}</th><th>${L('Nama', 'Name')}</th><th>${L('Detail', 'Detail')}</th><th></th></tr></thead>
        <tbody>${schemaRows}</tbody>
      </table></div>` : ''}
      ${r.data_hits.length ? `<h3>${L('Temuan Isi Data', 'Data Matches')} (${fmt(r.data_hits.length)})</h3>
      <div class="table-wrap" style="max-height:360px"><table>
        <thead><tr><th>${L('Tabel', 'Table')}</th><th>${L('Kolom Cocok', 'Matched Columns')}</th><th>${L('Cuplikan Baris', 'Row Preview')}</th><th></th></tr></thead>
        <tbody>${dataRows}</tbody>
      </table></div>` : ''}
      ${!total ? `<p class="muted small">${L('Tidak ada yang cocok dengan kata kunci tersebut.', 'Nothing matched that keyword.')}</p>` : ''}
    </div>`;
});

$('find-result').addEventListener('click', (e) => {
  if (!findLastReport) return;
  const fs = e.target.closest('[data-fschema]');
  if (fs) {
    safe(async () => {
      if ($('ds-conn').value !== findLastReport.conn_id) { $('ds-conn').value = findLastReport.conn_id; syncCombo($('ds-conn')); await dsConnChanged(); }
      if (ds.db !== findLastReport.db_name) await dsSelectDb(findLastReport.db_name);
      ds.tab = 'cols';
      await dsOpenTable(fs.dataset.fschema);
    })();
    return;
  }
  const fd = e.target.closest('[data-fdata]');
  if (fd) {
    const h = findLastReport.r.data_hits[Number(fd.dataset.fdata)];
    if (!h) return;
    safe(async () => {
      if ($('ds-conn').value !== findLastReport.conn_id) { $('ds-conn').value = findLastReport.conn_id; syncCombo($('ds-conn')); await dsConnChanged(); }
      if (ds.db !== findLastReport.db_name) await dsSelectDb(findLastReport.db_name);
      ds.tab = 'data';
      ds.dataFilterCol = h.filter_col || '';
      ds.dataFilterOp = h.filter_col ? 'eq' : 'contains';
      ds.dataFilterVal = h.filter_val || '';
      ds.dataSortCol = '';
      ds.dataSortDir = '';
      await dsOpenTable(h.table, { keepFilter: true });
    })();
  }
});

/* ------------------------------------------------------------- Export / Import CSV & Excel */
const tabState = { autoPath: '', dir: '', preview: null, tgtCols: [], map: [] };

function tabularSetMode(mode) {
  $$('#tab-mode .seg-btn').forEach((b) => {
    const on = b.dataset.tmode === mode;
    b.classList.toggle('active', on);
    b.setAttribute('aria-selected', String(on));
  });
  $('tab-export').hidden = mode !== 'export';
  $('tab-import').hidden = mode !== 'import';
}
$('tab-mode').addEventListener('click', (e) => { const b = e.target.closest('[data-tmode]'); if (b) tabularSetMode(b.dataset.tmode); });

function tabularSyncExFmt() {
  const isCsv = $('tab-ex-fmt').value === 'csv';
  $('tab-ex-delim-wrap').hidden = !isCsv;
  $('tab-ex-bom-wrap').hidden = !isCsv;
  const p = $('tab-ex-path').value.trim();
  if (p) $('tab-ex-path').value = p.replace(/\.(csv|xlsx)$/i, '') + (isCsv ? '.csv' : '.xlsx');
}
$('tab-ex-fmt').addEventListener('change', tabularSyncExFmt);

async function tabularSuggestExPath() {
  const tbl = $('tab-ex-table').value;
  const cur = $('tab-ex-path').value.trim();
  if (!tbl || (cur && cur !== tabState.autoPath)) return;
  if (!tabState.dir) tabState.dir = await api('default_export_dir').catch(() => '');
  if (!tabState.dir) return;
  const ext = $('tab-ex-fmt').value === 'csv' ? '.csv' : '.xlsx';
  tabState.autoPath = joinPath(tabState.dir, `${tbl.replace(/[^\w.-]/g, '_')}_${dumpStamp()}${ext}`);
  $('tab-ex-path').value = tabState.autoPath;
}

async function tabularEnter() {
  if (!$('tab-ex-conn').value && conns.length) {
    $('tab-ex-conn').value = ds.conn || conns[0].id;
    syncCombo($('tab-ex-conn'));
    await fillDbSelect($('tab-ex-conn'), $('tab-ex-db'));
    await fillTableSelect($('tab-ex-conn'), $('tab-ex-db'), $('tab-ex-table'));
    await tabularSuggestExPath();
  }
  if (!$('tab-im-conn').value && conns.length) {
    $('tab-im-conn').value = ds.conn || conns.find((x) => x.role !== 'source')?.id || conns[0].id;
    syncCombo($('tab-im-conn'));
    await fillDbSelect($('tab-im-conn'), $('tab-im-db'));
    await fillTableSelect($('tab-im-conn'), $('tab-im-db'), $('tab-im-table'));
  }
}

async function tabularOpenExport(connId, dbName, tableName) {
  await go('tabular');
  tabularSetMode('export');
  if (connId && [...$('tab-ex-conn').options].some((o) => o.value === connId)) {
    $('tab-ex-conn').value = connId;
    syncCombo($('tab-ex-conn'));
  }
  await fillDbSelect($('tab-ex-conn'), $('tab-ex-db'));
  if (dbName && [...$('tab-ex-db').options].some((o) => o.value === dbName)) {
    $('tab-ex-db').value = dbName;
    syncCombo($('tab-ex-db'));
  }
  await fillTableSelect($('tab-ex-conn'), $('tab-ex-db'), $('tab-ex-table'));
  if (tableName && [...$('tab-ex-table').options].some((o) => o.value === tableName)) {
    $('tab-ex-table').value = tableName;
    syncCombo($('tab-ex-table'));
  }
  tabState.autoPath = '';
  $('tab-ex-path').value = '';
  await tabularSuggestExPath();
}

$('tab-ex-conn').addEventListener('change', safe(async () => { await fillDbSelect($('tab-ex-conn'), $('tab-ex-db')); await fillTableSelect($('tab-ex-conn'), $('tab-ex-db'), $('tab-ex-table')); await tabularSuggestExPath(); }));
$('tab-ex-db').addEventListener('change', safe(async () => { await fillTableSelect($('tab-ex-conn'), $('tab-ex-db'), $('tab-ex-table')); await tabularSuggestExPath(); }));
$('tab-ex-table').addEventListener('change', safe(tabularSuggestExPath));
$('tab-ex-browse').onclick = safe(async () => {
  const f = $('tab-ex-fmt').value;
  const p = await nativeFileDialog('save', {
    title: L('Simpan file export', 'Save export file'),
    defaultPath: $('tab-ex-path').value || undefined,
    filters: f === 'xlsx' ? [{ name: 'Excel (.xlsx)', extensions: ['xlsx'] }] : [{ name: 'CSV (.csv)', extensions: ['csv'] }],
  });
  if (p) $('tab-ex-path').value = p;
});
$('tab-ex-run').onclick = () => busy($('tab-ex-run'), async () => {
  const conn_id = $('tab-ex-conn').value, db_name = $('tab-ex-db').value, table = $('tab-ex-table').value;
  const path = $('tab-ex-path').value.trim(), fileFmt = $('tab-ex-fmt').value;
  if (!conn_id || !db_name || !table) throw L('Pilih koneksi, database, dan tabel sumber.', 'Select a connection, database, and source table.');
  if (!path) throw L('Pilih lokasi file tujuan.', 'Choose a destination file path.');
  const spec = {
    conn_id, db_name, table, path, format: fileFmt,
    delimiter: $('tab-ex-delim').value === '\\t' ? '\t' : $('tab-ex-delim').value,
    bom: $('tab-ex-bom').checked,
    where_clause: $('tab-ex-where').value.trim(),
    overwrite: false,
  };
  showProgress(`Export ${fileFmt.toUpperCase()}…`, `${db_name}.${table}`);
  let r;
  try { r = await api('export_table_tabular', { spec }); }
  catch (e) {
    if (!/sudah ada|already exists/i.test(String(e))) throw e;
    hideProgress();
    if (!(await dialog({ title: L('Timpa file?', 'Overwrite file?'), body: `<p>${esc(String(e))} ${L('Timpa file tersebut?', 'Overwrite that file?')}</p>`, yes: L('Timpa', 'Overwrite'), danger: true }))) return;
    showProgress(`Export ${fileFmt.toUpperCase()}…`, `${db_name}.${table}`);
    r = await api('export_table_tabular', { spec: { ...spec, overwrite: true } });
  } finally { hideProgress(); }
  $('tab-ex-result').innerHTML = `<div class="card"><div class="verdict ok"><div class="big">✓ ${L(`Export ${esc(r.format.toUpperCase())} selesai`, `${esc(r.format.toUpperCase())} export finished`)}</div><div class="detail">${fmt(r.rows)} ${L('baris', 'rows')} · ${fmt(r.columns)} ${L('kolom', 'columns')} · ${bytes(r.bytes)} · ${dur(r.duration_ms)}</div></div><p class="small mono">${esc(r.path)}</p></div>`;
  toast(L(`${fmt(r.rows)} baris diekspor.`, `${fmt(r.rows)} rows exported.`), 'ok');
});

$('tab-im-conn').addEventListener('change', safe(async () => { renderTgtWarn('tab-im-warn', $('tab-im-conn').value); await fillDbSelect($('tab-im-conn'), $('tab-im-db')); await fillTableSelect($('tab-im-conn'), $('tab-im-db'), $('tab-im-table')); }));
$('tab-im-db').addEventListener('change', safe(async () => { await fillTableSelect($('tab-im-conn'), $('tab-im-db'), $('tab-im-table')); }));
$('tab-im-browse').onclick = safe(async () => {
  const p = await nativeFileDialog('open', {
    title: L('Pilih file Excel (.xlsx) atau CSV (.csv)', 'Choose an Excel (.xlsx) or CSV (.csv) file'),
    multiple: false, directory: false,
    filters: [{ name: 'Spreadsheet (Excel / CSV)', extensions: ['xlsx', 'csv', 'tsv', 'txt'] }],
  });
  if (p) { $('tab-im-path').value = p; $('tab-im-sheet-wrap').hidden = !p.toLowerCase().endsWith('.xlsx'); $('tab-im-delim-wrap').hidden = p.toLowerCase().endsWith('.xlsx'); }
});

function tabularRenderImportMap() {
  const p = tabState.preview;
  if (!p) return;
  const tgtOpts = (sel) => `<option value="">${L('— Lewati kolom ini —', '— Skip this column —')}</option>` + tabState.tgtCols.map((c) =>
    `<option value="${esc(c.name)}" ${c.name === sel ? 'selected' : ''}>${esc(c.name)} (${esc(c.col_type)})</option>`).join('');
  $('tab-im-map').innerHTML = p.columns.map((cname, idx) => {
    const m = tabState.map[idx] || { target_col: '', empty_as_null: true, trim: true };
    const sampleVal = p.sample_rows.map((r) => r[idx]).find((v) => v != null && v !== '') || '';
    return `<tr data-tim-i="${idx}">
      <td class="mono"><b>${esc(cname)}</b></td>
      <td class="small muted mono">${esc(sampleVal.length > 40 ? sampleVal.slice(0, 40) + '…' : sampleVal || L('(kosong)', '(empty)'))}</td>
      <td><select data-tim-tgt="${idx}">${tgtOpts(m.target_col)}</select></td>
      <td>
        <label class="check small"><input type="checkbox" data-tim-null="${idx}" ${m.empty_as_null ? 'checked' : ''}> ${L('Kosong → NULL', 'Empty → NULL')}</label>
        <label class="check small"><input type="checkbox" data-tim-trim="${idx}" ${m.trim ? 'checked' : ''}> ${L('TRIM spasi', 'TRIM spaces')}</label>
      </td>
    </tr>`;
  }).join('');
  enhanceNames($('tab-im-map'), 'select[data-tim-tgt]');
}

function tabularAutoMapImport() {
  const p = tabState.preview;
  if (!p) return;
  const byLower = Object.fromEntries(tabState.tgtCols.map((c) => [c.name.toLowerCase(), c.name]));
  tabState.map = p.columns.map((cname) => ({
    target_col: byLower[cname.toLowerCase().trim()] || '',
    empty_as_null: true,
    trim: true,
  }));
  tabularRenderImportMap();
}

async function tabularLoadImportPreview(sheetOverride = '') {
  const path = $('tab-im-path').value.trim();
  const connId = $('tab-im-conn').value, dbName = $('tab-im-db').value, table = $('tab-im-table').value;
  if (!path) throw L('Pilih file Excel (.xlsx) atau CSV terlebih dahulu.', 'Select an Excel (.xlsx) or CSV file first.');
  if (!connId || !dbName || !table) throw L('Pilih koneksi, database, dan tabel tujuan.', 'Select a connection, database, and target table.');
  const delim = $('tab-im-delim').value === '\\t' ? '\t' : $('tab-im-delim').value;
  const [p, cols] = await Promise.all([
    api('import_tabular_preview', { req: { path, format: '', sheet: sheetOverride, delimiter: delim, has_header: $('tab-im-header').checked } }),
    api('list_columns', { connId, dbName, table }),
  ]);
  tabState.preview = p;
  tabState.tgtCols = cols;
  $('tab-im-sheet-wrap').hidden = p.format !== 'xlsx';
  $('tab-im-delim-wrap').hidden = p.format === 'xlsx';
  if (p.format === 'xlsx') {
    $('tab-im-sheet').innerHTML = p.sheets.map((s) => `<option value="${esc(s)}" ${s === p.active_sheet ? 'selected' : ''}>${esc(s)}</option>`).join('');
  }
  $('tab-im-meta').textContent = `${p.format.toUpperCase()}${p.active_sheet ? ` · Sheet "${p.active_sheet}"` : ''} · ${fmt(p.total_rows)} ${L('baris data', 'data rows')} · ${fmt(p.columns.length)} ${L('kolom file', 'file columns')} → ${dbName}.${table}`;
  tabularAutoMapImport();
  $('tab-im-sample').innerHTML = `<h3>${L('Contoh isi file (maks 10 baris)', 'Sample file rows (max 10 rows)')}</h3>
    <div class="table-wrap" style="max-height:220px"><table class="data-table">
      <thead><tr>${p.columns.map((c) => `<th>${esc(c)}</th>`).join('')}</tr></thead>
      <tbody>${p.sample_rows.map((r) => `<tr>${p.columns.map((_, i) => `<td class="mono">${esc(r[i] ?? '')}</td>`).join('')}</tr>`).join('') || `<tr><td class="muted">${L('Tidak ada baris data.', 'No data rows.')}</td></tr>`}</tbody>
    </table></div>`;
  $('tab-im-map-card').hidden = false;
  $('tab-im-result').innerHTML = '';
}

$('tab-im-preview').onclick = (e) => busy(e.currentTarget, () => tabularLoadImportPreview($('tab-im-sheet').value || ''));
$('tab-im-sheet').addEventListener('change', () => safe(() => tabularLoadImportPreview($('tab-im-sheet').value))());
$('tab-im-automap').onclick = tabularAutoMapImport;
$('tab-im-map').addEventListener('change', (e) => {
  const el = e.target;
  if (el.dataset.timTgt != null) tabState.map[Number(el.dataset.timTgt)].target_col = el.value;
  if (el.dataset.timNull != null) tabState.map[Number(el.dataset.timNull)].empty_as_null = el.checked;
  if (el.dataset.timTrim != null) tabState.map[Number(el.dataset.timTrim)].trim = el.checked;
});

$('tab-im-run').onclick = async () => {
  if (!tabState.preview) throw L('Klik Pratinjau & Petakan Kolom terlebih dahulu.', 'Click Preview & Map Columns first.');
  const mappings = tabState.map.map((m, idx) => ({ file_col: idx, target_col: m.target_col, empty_as_null: m.empty_as_null, trim: m.trim })).filter((m) => m.target_col);
  if (!mappings.length) throw L('Petakan minimal satu kolom tujuan.', 'Map at least one target column.');
  const conn_id = $('tab-im-conn').value, db_name = $('tab-im-db').value, table = $('tab-im-table').value;
  const write_mode = $('tab-im-mode').value, atomic = $('tab-im-atomic').checked;
  const ok = await dialog({
    title: L(`Impor ${fmt(tabState.preview.total_rows)} baris ke ${table}?`, `Import ${fmt(tabState.preview.total_rows)} rows into ${table}?`),
    body: `<ul>
      <li>${L('Tujuan:', 'Target:')} <span class="mono">${esc(db_name)}.${esc(table)}</span></li>
      <li>${fmt(mappings.length)} ${L('kolom dipetakan', 'columns mapped')} · ${L('Mode', 'Mode')} <b>${esc(write_mode)}</b></li>
      <li>${atomic ? L('Atomik: jika gagal, seluruh baris di-ROLLBACK.', 'Atomic: on failure, all rows are rolled back.') : L('Non-atomik: batch yang sudah ditulis tetap tersimpan.', 'Non-atomic: committed batches remain saved.')}</li>
    </ul>`,
    yes: L('Mulai Import', 'Start Import'),
  });
  if (!ok) return;
  showProgress(L('Mengimpor data…', 'Importing data…'), `${fmt(tabState.preview.total_rows)} ${L('baris', 'rows')} → ${table}`);
  try {
    const r = await api('import_tabular_run', {
      spec: {
        conn_id, db_name, table,
        path: $('tab-im-path').value.trim(),
        format: '',
        sheet: $('tab-im-sheet').value || '',
        delimiter: $('tab-im-delim').value === '\\t' ? '\t' : $('tab-im-delim').value,
        has_header: $('tab-im-header').checked,
        write_mode, atomic, batch_size: 500, mappings,
      },
    });
    $('tab-im-result').innerHTML = `
      <div class="card">
        <div class="verdict ${r.ok ? 'ok' : 'err'}">
          <div class="big">${r.ok ? L('✓ Import selesai', '✓ Import finished') : L('✕ Import gagal', '✕ Import failed')}</div>
          <div class="detail">${r.error ? esc(r.error) : `${fmt(r.rows_written)} ${L('ditulis', 'written')} · ${fmt(r.rows_skipped)} ${L('dilewati', 'skipped')} · ${dur(r.duration_ms)}`}</div>
        </div>
        ${r.rolled_back ? `<div class="callout warn">↩ <b>ROLLBACK</b> — ${L('seluruh perubahan dibatalkan karena gagal di tengah.', 'all changes were rolled back after a mid-import failure.')}</div>` : ''}
      </div>`;
    toast(r.ok ? L(`${fmt(r.rows_written)} baris berhasil diimpor.`, `${fmt(r.rows_written)} rows imported successfully.`) : L('Import gagal — lihat detail.', 'Import failed — see details.'), r.ok ? 'ok' : 'err');
  } catch (e) { fail(e); }
  finally { hideProgress(); }
};

/* ------------------------------------------------------------- Bandingkan Skema (Structure Sync) */
const diffState = { report: null, req: null, selected: new Set(), filter: 'actionable' };

function diffUpdateEnv() {
  const s = conns.find((x) => x.id === $('diff-src-conn')?.value);
  const t = conns.find((x) => x.id === $('diff-tgt-conn')?.value);
  if ($('diff-src-env')) $('diff-src-env').innerHTML = `${envBadge(s?.env)} ${connTagBadge(s)} ${roBadge(s)}`;
  if ($('diff-tgt-env')) $('diff-tgt-env').innerHTML = `${envBadge(t?.env)} ${connTagBadge(t)} ${roBadge(t)}`;
  // PostgreSQL tidak punya engine tabel.
  if ($('diff-engine-opt')) $('diff-engine-opt').hidden = isPgConn(s) || isPgConn(t);
}

async function diffEnter() {
  if (!$('diff-src-conn').value && conns.length) {
    $('diff-src-conn').value = ds.conn || conns.find((x) => x.role === 'source')?.id || conns[0].id;
    syncCombo($('diff-src-conn'));
    await fillDbSelect($('diff-src-conn'), $('diff-src-db'));
    if (ds.db && ds.conn === $('diff-src-conn').value && [...$('diff-src-db').options].some((o) => o.value === ds.db)) {
      $('diff-src-db').value = ds.db;
      syncCombo($('diff-src-db'));
    }
  } else if ($('diff-src-conn').value && !$('diff-src-db').options.length) {
    await fillDbSelect($('diff-src-conn'), $('diff-src-db'));
  }
  if (!$('diff-tgt-conn').value && conns.length) {
    const tgtPref = conns.find((x) => x.role === 'target')?.id || conns.find((x) => x.id !== $('diff-src-conn').value)?.id || conns[0].id;
    $('diff-tgt-conn').value = tgtPref;
    syncCombo($('diff-tgt-conn'));
    await fillDbSelect($('diff-tgt-conn'), $('diff-tgt-db'));
  } else if ($('diff-tgt-conn').value && !$('diff-tgt-db').options.length) {
    await fillDbSelect($('diff-tgt-conn'), $('diff-tgt-db'));
  }
  diffUpdateEnv();
}

async function diffOpenSrc(connId, dbName) {
  await go('diff');
  if (connId && [...$('diff-src-conn').options].some((o) => o.value === connId)) {
    $('diff-src-conn').value = connId;
    syncCombo($('diff-src-conn'));
  }
  await fillDbSelect($('diff-src-conn'), $('diff-src-db'));
  if (dbName && [...$('diff-src-db').options].some((o) => o.value === dbName)) {
    $('diff-src-db').value = dbName;
    syncCombo($('diff-src-db'));
  }
  diffUpdateEnv();
}

$('diff-src-conn').addEventListener('change', safe(async () => { diffUpdateEnv(); await fillDbSelect($('diff-src-conn'), $('diff-src-db')); }));
$('diff-tgt-conn').addEventListener('change', safe(async () => { diffUpdateEnv(); await fillDbSelect($('diff-tgt-conn'), $('diff-tgt-db')); }));

function diffSelectedPlan() {
  const rep = diffState.report;
  if (!rep) return { tables: [], statements: [], destructive: false };
  const rank = { ONLY_SRC: 0, DIFF: 1, ONLY_TGT: 2, SAME: 3 };
  const chosen = rep.tables
    .filter((t) => diffState.selected.has(t.table) && t.statements.length)
    .sort((a, b) => (rank[a.status] ?? 9) - (rank[b.status] ?? 9) || a.table.localeCompare(b.table));
  const statements = [];
  let destructive = false;
  for (const t of chosen) {
    if (t.destructive) destructive = true;
    for (const s of t.statements) statements.push(s);
  }
  return { tables: chosen, statements, destructive };
}

function diffRenderResult() {
  const rep = diffState.report;
  const box = $('diff-result');
  if (!rep) { box.innerHTML = ''; return; }
  const totalDiff = rep.only_src + rep.modified + rep.only_tgt;
  const stLabel = {
    ONLY_SRC: ['ok', L('+ BARU DI SUMBER', '+ NEW ON SOURCE')],
    DIFF: ['warn', L('~ BERBEDA', '~ MODIFIED')],
    ONLY_TGT: ['err', L('− HANYA DI TUJUAN', '− ONLY IN TARGET')],
    SAME: ['', L('= IDENTIK', '= IDENTICAL')],
  };
  const visible = rep.tables.filter((t) => {
    if (diffState.filter === 'actionable') return t.status !== 'SAME';
    if (diffState.filter === 'all') return true;
    return t.status === diffState.filter;
  });
  const plan = diffSelectedPlan();
  const sqlPreview = plan.statements.map((s) => s.trim().replace(/;+$/, '') + ';').join('\n\n');
  const filterBtn = (k, label, n) => `<button type="button" class="btn small tr-chip ${diffState.filter === k ? 'active' : ''}" data-df="${k}">${label} <span class="cnt">${fmt(n)}</span></button>`;

  const listHtml = visible.length ? visible.map((t) => {
    const [bcls, blbl] = stLabel[t.status] || ['', t.status];
    const hasSql = t.statements.length > 0;
    const checked = hasSql && diffState.selected.has(t.table);
    return `<div class="diff-item ${t.destructive ? 'is-destructive' : ''}">
      <div class="diff-item-head">
        ${hasSql
          ? `<label class="diff-pick"><input type="checkbox" data-dtbl="${esc(t.table)}" ${checked ? 'checked' : ''}> ${esc(t.table)}</label>`
          : `<span class="mono" style="font-weight:650">${esc(t.table)}</span>`}
        <span class="badge ${bcls}">${blbl}</span>
        ${t.destructive ? `<span class="badge err">${L('DESTRUKTIF', 'DESTRUCTIVE')}</span>` : ''}
        <span class="grow"></span>
        ${hasSql ? `<span class="small muted mono">${fmt(t.statements.length)} SQL</span>` : ''}
      </div>
      ${t.changes.length ? `<ul class="diff-changes">${t.changes.map((c) => `<li>${esc(c)}</li>`).join('')}</ul>` : ''}
      ${t.warnings.map((w) => `<div class="small ${w.level === 'danger' ? 'danger-text' : 'muted'}" style="margin:4px 0 0 24px">⚠ ${esc(w.message)}</div>`).join('')}
    </div>`;
  }).join('') : `<div class="muted small pad">${totalDiff === 0 && diffState.filter === 'actionable' ? L('Semua tabel sudah identik.', 'All tables are identical.') : L('Tidak ada tabel pada filter ini.', 'No tables match this filter.')}</div>`;

  box.innerHTML = `
    <div class="card">
      <div class="verdict ${totalDiff === 0 ? 'ok' : rep.modified || rep.only_src ? 'warn' : 'info'}">
        <div class="big">${totalDiff === 0 ? L('✓ Struktur database identik', '✓ Database schemas are identical') : L(`${fmt(rep.only_src + rep.modified)} tabel siap disinkronkan`, `${fmt(rep.only_src + rep.modified)} tables ready to sync`)}</div>
        <div class="detail">${esc(rep.src_db)} → ${esc(rep.tgt_db)} · ${fmt(rep.same)} ${L('identik', 'identical')} · ${fmt(rep.modified)} ${L('berbeda', 'modified')} · ${fmt(rep.only_src)} ${L('baru', 'new')} · ${fmt(rep.only_tgt)} ${L('hanya di tujuan', 'only in target')} · ${dur(rep.duration_ms)}</div>
      </div>
      <div class="card-head" style="margin-bottom:8px">
        <div class="tr-chips">
          ${filterBtn('actionable', L('Perlu perhatian', 'Needs attention'), totalDiff)}
          ${filterBtn('DIFF', L('Berbeda', 'Modified'), rep.modified)}
          ${filterBtn('ONLY_SRC', L('Baru di sumber', 'New on source'), rep.only_src)}
          ${filterBtn('ONLY_TGT', L('Hanya di tujuan', 'Only in target'), rep.only_tgt)}
          ${filterBtn('SAME', L('Identik', 'Identical'), rep.same)}
          ${filterBtn('all', L('Semua', 'All'), rep.tables.length)}
        </div>
        <div class="actions tight">
          <button type="button" class="btn small" id="diff-sel-safe">${L('Pilih non-destruktif', 'Select non-destructive')}</button>
          <button type="button" class="btn small ghost" id="diff-sel-none">${L('Kosongkan', 'Clear')}</button>
        </div>
      </div>
      <div>${listHtml}</div>
      <div class="diff-sql-card">
        <div class="card-head">
          <h3>${L(`Pratinjau SQL Sinkronisasi (${fmt(plan.statements.length)} statement dari ${fmt(plan.tables.length)} tabel)`, `Sync SQL Preview (${fmt(plan.statements.length)} statements from ${fmt(plan.tables.length)} tables)`)}</h3>
          <button type="button" class="btn small" id="diff-copy" ${plan.statements.length ? '' : 'disabled'}>${L('Salin SQL', 'Copy SQL')}</button>
        </div>
        <div class="pre-wrap diff-sql-pre"><pre>${sqlPreview ? esc(sqlPreview) : L('(Pilih minimal satu tabel yang memiliki perubahan SQL di atas.)', '(Select at least one table with SQL changes above.)')}</pre></div>
        <div class="actions" style="margin-top:10px">
          <button type="button" class="btn ${plan.destructive ? 'danger' : 'go'}" id="diff-apply" ${plan.statements.length ? '' : 'disabled'}>▶ ${L('Jalankan Sinkronisasi', 'Run Sync')} (${fmt(plan.statements.length)})</button>
        </div>
      </div>
      <div id="diff-sync-res"></div>
    </div>`;
}

async function diffRunCompare() {
  const src_conn = $('diff-src-conn').value, src_db = $('diff-src-db').value;
  const tgt_conn = $('diff-tgt-conn').value, tgt_db = $('diff-tgt-db').value;
  if (!src_conn || !src_db) throw L('Pilih koneksi dan database sumber.', 'Select source connection and database.');
  if (!tgt_conn || !tgt_db) throw L('Pilih koneksi dan database tujuan.', 'Select target connection and database.');
  const req = {
    src_conn, src_db, tgt_conn, tgt_db,
    ignore_collation: $('diff-ignore-collation').checked,
    ignore_engine: $('diff-ignore-engine').checked,
    include_drops: $('diff-include-drops').checked,
    tables: [],
  };
  showProgress(L('Membandingkan skema…', 'Comparing schemas…'), `${src_db} → ${tgt_db}`);
  let rep;
  try { rep = await api('schema_diff', { req }); }
  finally { hideProgress(); }
  diffState.req = req;
  diffState.report = rep;
  diffState.filter = (rep.only_src + rep.modified + rep.only_tgt) > 0 ? 'actionable' : 'all';
  diffState.selected = new Set(rep.tables.filter((t) => t.statements.length && !t.destructive).map((t) => t.table));
  diffRenderResult();
}

$('diff-run').onclick = (e) => busy(e.currentTarget, diffRunCompare);
$('diff-result').addEventListener('click', (e) => {
  const fb = e.target.closest('[data-df]');
  if (fb) { diffState.filter = fb.dataset.df; diffRenderResult(); return; }
  if (e.target.id === 'diff-sel-safe') {
    diffState.selected = new Set((diffState.report?.tables || []).filter((t) => t.statements.length && !t.destructive).map((t) => t.table));
    diffRenderResult();
    return;
  }
  if (e.target.id === 'diff-sel-none') {
    diffState.selected.clear();
    diffRenderResult();
    return;
  }
  if (e.target.id === 'diff-copy') {
    const plan = diffSelectedPlan();
    if (plan.statements.length) copyText(plan.statements.map((s) => s.trim().replace(/;+$/, '') + ';').join('\n\n'), L('SQL sinkronisasi disalin ke clipboard.', 'Sync SQL copied to clipboard.'));
    return;
  }
  if (e.target.id === 'diff-apply') {
    safe(async () => {
      const plan = diffSelectedPlan();
      const req = diffState.req;
      if (!req || !plan.statements.length) throw L('Pilih minimal satu tabel untuk disinkronkan.', 'Select at least one table to synchronize.');
      const tc = conns.find((x) => x.id === req.tgt_conn);
      const isProd = tc?.env === 'prod';
      const needAck = plan.destructive || isProd;
      const previewSql = plan.statements.map((s) => s.trim().replace(/;+$/, '') + ';').join('\n\n');
      const ok = await dialog({
        title: L(`Sinkronkan ${fmt(plan.tables.length)} tabel ke ${req.tgt_db}?`, `Sync ${fmt(plan.tables.length)} tables to ${req.tgt_db}?`),
        wide: true,
        danger: plan.destructive || isProd,
        yes: L('Jalankan DDL Sekarang', 'Run DDL Now'),
        ack: needAck ? L(`Saya sudah meninjau ${fmt(plan.statements.length)} perintah DDL di atas${isProd ? ' pada server PRODUKSI' : ''}.`, `I have reviewed the ${fmt(plan.statements.length)} DDL statements above${isProd ? ' on a PRODUCTION server' : ''}.`) : null,
        body: `
          <p>${L('Target:', 'Target:')} <b>${esc(tc?.name || req.tgt_conn)}</b> ${envBadge(tc?.env)} · <span class="mono">${esc(req.tgt_db)}</span></p>
          <p class="hint">${isPgConn(tc) ? L('Semua perintah dijalankan dalam SATU transaksi: bila ada yang gagal, tidak ada yang berubah (ROLLBACK).', 'All statements run in ONE transaction: if any fails, nothing changes (ROLLBACK).') : L('Perintah DDL dijalankan dalam strict mode. Catatan MariaDB: DDL meng-commit otomatis per statement.', 'DDL commands execute in strict mode. MariaDB note: DDL auto-commits per statement.')}</p>
          <div class="pre-wrap" style="max-height:240px;overflow:auto"><pre>${esc(previewSql)}</pre></div>`,
      });
      if (!ok) return;
      const res = await busy($('diff-apply'), () => api('schema_sync_apply', {
        spec: {
          tgt_conn: req.tgt_conn,
          tgt_db: req.tgt_db,
          statements: plan.statements,
          confirm_destructive: needAck,
        },
      }));
      if (!res) return;
      dropTableCache(req.tgt_conn, req.tgt_db);
      $('diff-sync-res').innerHTML = `
        <div class="verdict ${res.ok ? 'ok' : 'err'}" style="margin-top:12px">
          <div class="big">${res.ok ? L(`✓ ${fmt(res.executed.length)} statement berhasil dijalankan`, `✓ ${fmt(res.executed.length)} statements executed successfully`) : L('✕ Sinkronisasi berhenti karena error', '✕ Synchronization stopped due to error')}</div>
          <div class="detail">${res.error ? L(`${esc(res.error)} (${fmt(res.executed.length)} selesai sebelum gagal)`, `${esc(res.error)} (${fmt(res.executed.length)} finished before failure)`) : dur(res.duration_ms)}</div>
        </div>
        ${res.failed_statement ? `<div class="pre-wrap"><pre>${esc(res.failed_statement)}</pre></div>` : ''}
        <div class="actions tight"><button type="button" class="btn small" id="diff-recheck">${L('Bandingkan Ulang', 'Compare Again')}</button></div>`;
      if ($('diff-recheck')) $('diff-recheck').onclick = () => busy($('diff-recheck'), diffRunCompare);
      toast(res.ok ? L('Sinkronisasi skema selesai.', 'Schema synchronization finished.') : L('Sinkronisasi gagal — periksa detail error.', 'Synchronization failed — check error details.'), res.ok ? 'ok' : 'err');
    })();
  }
});
$('diff-result').addEventListener('change', (e) => {
  const cb = e.target.closest('input[data-dtbl]');
  if (!cb) return;
  cb.checked ? diffState.selected.add(cb.dataset.dtbl) : diffState.selected.delete(cb.dataset.dtbl);
  diffRenderResult();
});

/* ------------------------------------------------------------- Monitor Server (Process List) */
const monState = { snapshot: null, filter: 'active', timer: null, busy: false };

function monStopTimer() {
  if (monState.timer) { clearInterval(monState.timer); monState.timer = null; }
}

function monStartTimer() {
  monStopTimer();
  const sec = Number($('mon-auto')?.value || 0);
  if (!sec || currentView !== 'monitor') return;
  monState.timer = setInterval(() => {
    if (currentView !== 'monitor' || !$('lock')?.hidden) { monStopTimer(); return; }
    if (!monState.busy && $('mon-conn')?.value) monLoad(true).catch(() => {});
  }, sec * 1000);
}

function monUpdateEnv() {
  const c = conns.find((x) => x.id === $('mon-conn')?.value);
  if ($('mon-env')) $('mon-env').innerHTML = `${envBadge(c?.env)} ${connTagBadge(c)} ${roBadge(c)}`;
}

function monRender() {
  const snap = monState.snapshot;
  if (!snap) { $('mon-stats').innerHTML = ''; $('mon-body').innerHTML = ''; return; }
  const st = snap.stats;
  $('mon-stats').innerHTML = `<div class="mon-stats">
    <div class="stat"><div class="k">${L('Koneksi aktif', 'Active connections')}</div><div class="v">${fmt(st.threads_connected)}<span class="small muted"> / ${fmt(st.max_connections)}</span></div></div>
    <div class="stat"><div class="k">${L('Query berjalan', 'Running queries')}</div><div class="v">${fmt(st.threads_running)}</div></div>
    <div class="stat"><div class="k">${L('Antre row lock', 'Row lock waits')}</div><div class="v">${st.row_lock_waits ? `<span class="danger-text">${fmt(st.row_lock_waits)}</span>` : '0'}</div></div>
    <div class="stat"><div class="k">${L('Slow queries', 'Slow queries')}</div><div class="v">${connEngine(connById($('mon-conn')?.value)) === 'postgres' ? '—' : fmt(st.slow_queries)}</div></div>
    <div class="stat"><div class="k">Uptime</div><div class="v small">${esc(uptime(st.uptime_s))}</div><div class="small muted">${esc(snap.version)}</div></div>
  </div>`;

  const qv = ($('mon-q')?.value || '').toLowerCase().trim();
  const rows = snap.processes.filter((p) => {
    if (monState.filter === 'active' && p.command.toLowerCase() === 'sleep') return false;
    if (monState.filter === 'slow' && (p.command.toLowerCase() === 'sleep' || p.time < 5)) return false;
    if (!qv) return true;
    return [String(p.id), p.user, p.host, p.db, p.command, p.state, p.info].some((v) => (v || '').toLowerCase().includes(qv));
  });

  $('mon-body').innerHTML = `<div class="card">
    <div class="card-head">
      <h3>${L('Daftar Proses', 'Process List')} (${fmt(rows.length)} ${L('dari', 'of')} ${fmt(snap.processes.length)})</h3>
      <span class="small muted">${L('Waktu server:', 'Server time:')} <span class="mono">${esc(snap.server_time || '—')}</span></span>
    </div>
    <div class="table-wrap" style="max-height:520px"><table>
      <thead><tr><th>ID</th><th>User / Host</th><th>DB</th><th>Command</th><th>${L('Waktu', 'Time')}</th><th>State</th><th>Query SQL</th><th>${L('Aksi', 'Actions')}</th></tr></thead>
      <tbody>${rows.length ? rows.map((p) => {
        const tcls = p.command.toLowerCase() === 'sleep' ? '' : p.time >= 30 ? 'mon-time-crit' : p.time >= 5 ? 'mon-time-slow' : '';
        const dis = p.is_self || p.is_system;
        const whyDis = p.is_self ? L('Sesi monitor sendiri', 'Own monitor session') : p.is_system ? L('Proses internal server', 'Internal server process') : '';
        const tags = (p.is_self ? ` <span class="badge info">${L('Sesi ini', 'This session')}</span>` : '') + (p.is_system ? ` <span class="badge">${L('Sistem', 'System')}</span>` : '');
        const durUnit = L('dtk', 's');
        return `<tr>
          <td class="mono num">${esc(p.id)}</td>
          <td><div><b>${esc(p.user)}</b>${tags}</div><div class="small muted mono">${esc(p.host)}</div></td>
          <td class="mono small">${esc(p.db || '—')}</td>
          <td><span class="badge ${p.command.toLowerCase() === 'sleep' ? '' : 'ok'}">${esc(p.command)}</span></td>
          <td class="num mon-time ${tcls}">${fmt(p.time)} ${durUnit}</td>
          <td class="small muted">${esc(p.state || '—')}</td>
          <td>${p.info ? `<button type="button" class="mon-sql-btn" data-msql="${esc(p.id)}" title="${L('Klik untuk melihat SQL lengkap', 'Click to view full SQL')}">${esc(p.info)}</button>` : '<span class="muted small">—</span>'}</td>
          <td class="actions tight">
            <button type="button" class="btn small" data-mkill="query" data-mid="${esc(p.id)}" ${dis ? `disabled title="${esc(whyDis)}"` : `title="${L('Hentikan query yang sedang berjalan (KILL QUERY)', 'Stop running query (KILL QUERY)')}"`}>Stop Query</button>
            <button type="button" class="btn small danger ghost" data-mkill="connection" data-mid="${esc(p.id)}" ${dis ? `disabled title="${esc(whyDis)}"` : `title="${L('Putuskan koneksi ini (KILL CONNECTION)', 'Terminate this connection (KILL CONNECTION)')}"`}>${L('Putus', 'Kill')}</button>
          </td>
        </tr>`;
      }).join('') : `<tr><td colspan="8" class="muted">${L('Tidak ada proses yang cocok dengan filter.', 'No processes match the filter.')}</td></tr>`}</tbody>
    </table></div>
  </div>`;
}

async function monLoad(quiet = false) {
  const connId = $('mon-conn')?.value;
  if (!connId) { monState.snapshot = null; monRender(); return; }
  if (monState.busy) return;
  monState.busy = true;
  try {
    monUpdateEnv();
    monState.snapshot = await api('monitor_snapshot', { connId });
    monRender();
  } catch (e) {
    if (!quiet) throw e;
  } finally {
    monState.busy = false;
  }
}

async function monEnter() {
  if (!$('mon-conn').value && conns.length) {
    $('mon-conn').value = ds.conn || conns[0].id;
    syncCombo($('mon-conn'));
  }
  monUpdateEnv();
  await monLoad();
  monStartTimer();
}

async function monOpenConn(connId) {
  await go('monitor');
  if (connId && [...$('mon-conn').options].some((o) => o.value === connId)) {
    $('mon-conn').value = connId;
    syncCombo($('mon-conn'));
  }
  monUpdateEnv();
  await monLoad();
}

$('mon-conn').addEventListener('change', safe(async () => { monUpdateEnv(); await monLoad(); }));
$('mon-refresh').onclick = (e) => busy(e.currentTarget, () => monLoad(false));
$('mon-auto').addEventListener('change', monStartTimer);
$('mon-q').addEventListener('input', monRender);
$('mon-filter').addEventListener('click', (e) => {
  const b = e.target.closest('[data-mf]');
  if (!b) return;
  monState.filter = b.dataset.mf;
  $$('#mon-filter .seg-btn').forEach((x) => {
    const on = x === b;
    x.classList.toggle('active', on);
    x.setAttribute('aria-selected', String(on));
  });
  monRender();
});

$('mon-body').addEventListener('click', (e) => {
  const sqlBtn = e.target.closest('[data-msql]');
  if (sqlBtn) {
    const p = monState.snapshot?.processes.find((x) => String(x.id) === sqlBtn.dataset.msql);
    if (!p) return;
    dialog({
      title: L(`SQL Proses #${p.id} (${p.user}@${p.host})`, `Process #${p.id} SQL (${p.user}@${p.host})`),
      wide: true,
      yes: L('Salin SQL', 'Copy SQL'),
      no: L('Tutup', 'Close'),
      body: `<div class="pre-wrap" style="max-height:360px;overflow:auto"><pre>${esc(p.info)}</pre></div>`,
    }).then((yes) => { if (yes) copyText(p.info, L('SQL proses disalin.', 'Process SQL copied.')); });
    return;
  }
  const killBtn = e.target.closest('[data-mkill]');
  if (!killBtn) return;
  const connId = $('mon-conn').value;
  const pid = Number(killBtn.dataset.mid);
  const mode = killBtn.dataset.mkill;
  const p = monState.snapshot?.processes.find((x) => x.id === pid);
  const c = conns.find((x) => x.id === connId);
  const isProd = c?.env === 'prod';
  safe(async () => {
    const ok = await dialog({
      title: mode === 'query' ? L(`Hentikan query proses #${pid}?`, `Stop query for process #${pid}?`) : L(`Putuskan koneksi proses #${pid}?`, `Kill connection for process #${pid}?`),
      danger: true,
      yes: mode === 'query' ? 'Stop Query' : L('Putus Koneksi', 'Kill Connection'),
      ack: isProd ? L(`Saya yakin menghentikan proses #${pid} di server PRODUKSI`, `I confirm terminating process #${pid} on PRODUCTION server`) : null,
      body: `<ul>
        <li>${L('Server:', 'Server:')} <b>${esc(c?.name || connId)}</b> ${envBadge(c?.env)}</li>
        <li>User: <span class="mono">${esc(p?.user || '-')}@${esc(p?.host || '-')}</span> · DB: <span class="mono">${esc(p?.db || '-')}</span> · ${L('Durasi:', 'Duration:')} ${fmt(p?.time || 0)} ${L('dtk', 's')}</li>
        ${p?.info ? `<li>SQL: <span class="mono small">${esc(p.info.slice(0, 220))}${p.info.length > 220 ? '…' : ''}</span></li>` : ''}
      </ul>`,
    });
    if (!ok) return;
    const msg = await busy(killBtn, () => api('monitor_kill', { req: { conn_id: connId, process_id: pid, mode } }));
    if (msg) toast(msg, 'ok');
    await monLoad(false);
  })();
});

/* ------------------------------------------------------------- Init */
window.addEventListener('error', (e) => fail(L('Kesalahan tak terduga: ', 'Unexpected error: ') + e.message));
window.addEventListener('unhandledrejection', (e) => fail(e.reason));
window.addEventListener('beforeunload', (e) => { if (isDirty() || dsDataPending() || ds.dataTx.active || qg.tabs.some((t) => t.inTx)) { e.preventDefault(); e.returnValue = ''; } });

(async function init() {
  if (typeof window.applyLang === 'function') window.applyLang(window.currentLang(), false);
  $$('select.combo').forEach(enhanceCombo);
  try {
    lockState = await T.core.invoke('call', { cmd: 'lock_status', args: {} });
    $('lock-now').hidden = !lockState.enabled;
    if (lockState.locked) { $('lock').hidden = false; paintLock(); await waitUnlock(); }
  } catch (e) { fail(e); }
  try { await loadConns(); } catch (e) { fail(e); }
  await trLoadSavedList().catch(() => {});
  api('pipeline_list').then((v) => { pl.list = v || []; }).catch(() => {});
  qInit();
  editConn(null);
  invalidatePreflight();
  const last = ls.get('view');
  if (!conns.length) await go('conn');
  else if (last && VIEWS.includes(last) && last !== 'home') await go(last);
  else renderHome().catch(fail);
  // Isi ulang pilihan dropdown yang diingat (koneksi → database → tabel). q-conn diatur oleh tab query.
  for (const [c] of [['clone-src'], ['merge-src'], ['tr-src'], ['tr-tgt']]) {
    if ($(c).value) $(c).dispatchEvent(new Event('change'));
  }
  if ($('audit-src').value) $('audit-src').dispatchEvent(new Event('change'));
})();
