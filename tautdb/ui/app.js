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
const fmt = (n) => Number(n || 0).toLocaleString('id-ID');
const bytes = (n) => {
  n = Number(n || 0);
  const u = ['B', 'KB', 'MB', 'GB', 'TB'];
  let i = 0;
  while (n >= 1024 && i < u.length - 1) { n /= 1024; i++; }
  return `${n.toFixed(i ? 1 : 0)} ${u[i]}`;
};
const dur = (ms) => ms < 1000 ? `${ms} md` : ms < 60000 ? `${(ms / 1000).toFixed(1)} dtk` : `${Math.floor(ms / 60000)} mnt ${Math.round((ms % 60000) / 1000)} dtk`;
const clone = (o) => JSON.parse(JSON.stringify(o));

const ls = {
  get(k, d = null) { try { const v = localStorage.getItem('ads.' + k); return v == null ? d : JSON.parse(v); } catch { return d; } },
  set(k, v) { try { localStorage.setItem('ads.' + k, JSON.stringify(v)); } catch { /* abaikan */ } },
};

/* ------------------------------------------------------------- Toast */
function toast(msg, kind = '') {
  const el = document.createElement('div');
  el.className = 'toast ' + kind;
  el.innerHTML = `<span>${esc(msg)}</span><button class="x" title="Tutup">✕</button>`;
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
function dialog({ title, body = '', yes = 'Lanjutkan', no = 'Batal', danger = false, ack = null, typeWord = null, wide = false, hideNo = false, onOpen = null }) {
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
function checklist(el, items, { placeholder = 'Cari…', emptyText = 'Tidak ada data.', selected = [] } = {}) {
  const state = new Set(selected.filter((v) => items.some((i) => i.value === v)));
  el.innerHTML = `
    <div class="cl-head">
      <input placeholder="${esc(placeholder)}">
      <button class="btn small" data-a="all">Pilih semua yang tampil</button>
      <button class="btn small ghost" data-a="none">Hapus pilihan</button>
      <span class="cl-count"></span>
    </div>
    <div class="cl-body"></div>`;
  const input = el.querySelector('input'), body = el.querySelector('.cl-body'), count = el.querySelector('.cl-count');
  const visible = () => {
    const qv = input.value.toLowerCase().trim();
    return items.filter((it) => !qv || it.label.toLowerCase().includes(qv));
  };
  const render = () => {
    const vis = visible();
    body.innerHTML = vis.length
      ? vis.map((it) => `<label class="check cl-item" title="${esc(it.label)}"><input type="checkbox" value="${esc(it.value)}" ${state.has(it.value) ? 'checked' : ''}> ${esc(it.label)}${it.hint ? `<span class="hint">${esc(it.hint)}</span>` : ''}</label>`).join('')
      : `<div class="muted small pad">${esc(emptyText)}</div>`;
    count.textContent = state.size ? `${fmt(state.size)} dari ${fmt(items.length)} dipilih` : `${fmt(items.length)} item · belum ada yang dipilih (= semua)`;
  };
  input.addEventListener('input', render);
  body.addEventListener('change', (e) => { e.target.checked ? state.add(e.target.value) : state.delete(e.target.value); render(); });
  el.querySelector('[data-a=all]').onclick = () => { visible().forEach((it) => state.add(it.value)); render(); };
  el.querySelector('[data-a=none]').onclick = () => { state.clear(); render(); };
  render();
  el._cl = { values: () => items.map((i) => i.value).filter((v) => state.has(v)) };
  return el._cl;
}

/* ------------------------------------------------------------- Navigasi */
let currentView = 'home';
// Urutan = pintasan ⌘1…⌘9; view sesudah indeks 9 tidak punya pintasan angka.
const VIEWS = ['home', 'conn', 'designer', 'query', 'audit', 'clone', 'transfer', 'reports', 'help', 'settings', 'merge', 'dump', 'maps', 'pipeline', 'find', 'tabular', 'diff', 'monitor'];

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
  if (view === 'find') findEnter().catch(fail);
  if (view === 'tabular') tabularEnter().catch(fail);
  if (view === 'diff') diffEnter().catch(fail);
  if (view === 'monitor') monEnter().catch(fail);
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
  b.title = (on ? 'Sembunyikan' : 'Tampilkan') + ' explorer database (⌘B)';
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
  if (!e.metaKey) return;
  if (!$('lock').hidden) { e.preventDefault(); return; }
  if (e.ctrlKey && e.key.toLowerCase() === 'l') { e.preventDefault(); lockNow(); return; }
  if (e.key === ',') { e.preventDefault(); go('settings'); return; }
  if (e.key.toLowerCase() === 'b' && !e.shiftKey && !e.altKey) { e.preventDefault(); explorerToggle(); return; }
  if (e.key.toLowerCase() === 'd' && e.shiftKey && !e.altKey && ds.db) { e.preventDefault(); dsDbSwitch(); return; }
  if (/^[1-9]$/.test(e.key)) { e.preventDefault(); go(VIEWS[Number(e.key) - 1]); }
  else if (e.key === 'Enter' && currentView === 'designer' && ds.obj?.tab === 'run' && $('rt-run')) { e.preventDefault(); rtRun(ds.obj); }
  else if (e.key.toLowerCase() === 's' && currentView === 'designer') { e.preventDefault(); if (ds.obj) dsObjSave(); else if (ds.design) dsSave(); }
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

function showProgress(title, msg = 'Menyiapkan…') {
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
  $('progress-msg').textContent = 'Membatalkan… query dihentikan lalu perubahan di-ROLLBACK.';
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
  verify: '<span class="badge ok" title="TLS, sertifikat & host diverifikasi">🔒 TLS</span>',
  verify_ca: '<span class="badge ok" title="TLS, rantai CA diverifikasi (nama host tidak)">🔒 TLS·CA</span>',
  insecure: '<span class="badge warn" title="Terenkripsi tetapi sertifikat tidak diverifikasi — rentan penyadapan">⚠ TLS</span>',
  off: '',
}[tlsMode(c)]);
const TLS_HINT = {
  off: '⚠ Tanpa enkripsi: data & password terkirim apa adanya di jaringan. Aktifkan TLS bila server mendukung.',
  verify: '🔒 Paling aman. Untuk server dengan sertifikat internal, isi file CA.',
  verify_ca: '🔒 Rantai sertifikat diverifikasi dengan file CA; nama host/IP tidak dicek.',
  insecure: '⚠ Terenkripsi, tetapi siapa pun di jaringan bisa menyamar sebagai server (man-in-the-middle). Gunakan hanya sementara.',
};
function tlsHint() {
  const f = $('conn-form'), m = f.tls_mode.value;
  $('tls-ca-wrap').hidden = m === 'off' || m === 'insecure';
  $('tls-hint').textContent = tt('tls.' + m, null, TLS_HINT[m] || '');
  $('tls-hint').className = 'hint ' + (m === 'off' || m === 'insecure' ? 'danger-text' : '');
}
$('conn-form').tls_mode.addEventListener('change', tlsHint);

const tt = (k, vars, fb) => (typeof window.t === 'function' ? window.t(k, vars) : fb);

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
    ? `Database <span class="hint">${esc(tt('conn.db_schema_hint', null, '(default: postgres)'))}</span>`
    : `${esc(tt('conn.default_db', null, 'Database default'))} <span class="hint">${esc(tt('common.optional', null, '(opsional)'))}</span>`;
  f.default_db.placeholder = isPg ? 'postgres' : 'mis. my_database';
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
  if (!navigator.clipboard) return toast('Clipboard tidak tersedia di lingkungan ini.', 'err');
  navigator.clipboard.writeText(text).then(() => {
    if (btn) {
      const old = btn.textContent;
      btn.textContent = '✓ Tersalin';
      setTimeout(() => { btn.textContent = old; }, 1400);
    }
    toast('Konfigurasi disalin ke clipboard.', 'ok');
  }).catch(() => toast('Gagal menyalin ke clipboard.', 'err'));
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
          if (!$('prov-version').value.trim()) $('prov-version').placeholder = `Otomatis: ${p.version}`;
          if (!$('prov-port').value) $('prov-port').placeholder = String(p.port);
          if (!$('prov-container').value.trim()) $('prov-container').placeholder = p.container_name;
          if ($('prov-volume-name') && !$('prov-volume-name').value.trim() && p.storage_mode === 'volume' && p.storage_source) {
            $('prov-volume-name').placeholder = `Otomatis: ${p.storage_source}`;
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
          stEl.innerHTML = `<span class="badge ok">${esc(rtName)} v${esc(st.server_version || '?')} aktif</span>`;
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
    engine: connEngine(c), name: c.name + ' (salinan)', host: c.host, port: c.port || 3306,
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
  toast(connEngine(c) === 'sqlite' ? 'Salinan dibuat. Klik Simpan.' : 'Salinan dibuat. Isi password lalu Simpan.');
};

$('conn-form').addEventListener('submit', (e) => {
  e.preventDefault();
  busy(e.submitter, async () => {
    const data = formData();
    if (data.engine !== 'sqlite' && !data.id && !data.pass && !(await dialog({ title: 'Simpan tanpa password?', body: '<p>Password kosong. Lanjutkan bila akun ini memang tanpa password.</p>', yes: 'Simpan' }))) return;
    const saved = await api('save_connection', { conn: data });
    editingId = saved.id;
    await loadConns();
    editConn(saved.id);
    toast(data.engine === 'sqlite' ? 'Koneksi SQLite tersimpan.' : 'Koneksi tersimpan. Password aman di Keychain.', 'ok');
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
      <div class="verdict ok" style="margin-top:14px"><div class="big">✓ Terhubung</div><div class="detail">${esc(i.version)} · ${r.latency_ms} md</div></div>
      ${r.lifecycle ? lifeBanner(r.lifecycle, !!data.id) : ''}
      <div class="stats">
        <div class="stat"><div class="k">Versi</div><div class="v">${i.major}.${i.minor}.${i.patch}</div></div>
        <div class="stat"><div class="k">Engine</div><div class="v">${esc(vendor)}</div></div>
        <div class="stat"><div class="k">${nsLabel}</div><div class="v">${r.databases.length}</div></div>
        <div class="stat"><div class="k">Charset</div><div class="v small">${esc(i.charset)}</div><div class="small muted">${esc(i.collation)}</div></div>
      </div>
      ${isSq ? `<div class="small"><b>File:</b> <span class="mono">${esc(data.host)}</span></div>` : `
      <div class="small"><b>Enkripsi:</b> ${r.tls_version ? `<span class="badge ${r.tls_mode === 'insecure' ? 'warn' : 'ok'}">🔒 ${esc(r.tls_version)}</span> <span class="mono">${esc(r.tls_cipher)}</span>${r.tls_mode === 'insecure' ? ' <span class="danger-text">— sertifikat TIDAK diverifikasi</span>' : ' — sertifikat terverifikasi'}` : '<span class="badge warn">⚠ TIDAK TERENKRIPSI</span>'}</div>
      <div class="small"><b>Login sebagai:</b> <span class="mono">${esc(i.current_user)}</span></div>`}
      ${i.sql_mode ? `<div class="small"><b>sql_mode:</b> <span class="mono">${esc(i.sql_mode)}</span></div>` : (isMysqlFamily({ engine: i.engine }) ? '<div class="small"><b>sql_mode:</b> <span class="mono">(kosong — non-strict)</span></div>' : '')}
      ${r.pg_databases?.length ? `<div class="small"><b>Database di server:</b> <span class="mono">${esc(r.pg_databases.join(', '))}</span></div>` : ''}
      ${r.grants?.length ? `<h3>Hak akses</h3><pre>${esc(r.grants.join('\n'))}</pre>` : ''}
      ${data.id ? '' : '<p class="hint" style="margin-top:8px">Koneksi berhasil — jangan lupa klik <b>Simpan</b>.</p>'}`;
  } catch (err) {
    if (data.id) connStatus[data.id] = 'err';
    $('conn-test-result').innerHTML = `<div class="verdict err" style="margin-top:14px"><div class="big">✕ Gagal terhubung</div><div class="detail">${esc(err)}</div></div>
      <p class="small"><a data-goto-help="masalah">Lihat pemecahan masalah →</a></p>`;
  }
  renderConnList();
});

/* ------------------------------------------------------------- Detail server & rekomendasi upgrade */
const LIFE = {
  kritis: ['err', '⛔ KRITIS — harus segera di-upgrade'],
  segera: ['warn', '⚠ Segera jadwalkan upgrade'],
  disarankan: ['info', 'ℹ Upgrade disarankan (tidak mendesak)'],
  terbaru: ['ok', '✓ Versi direkomendasikan'],
  tidak_dikenal: ['info', '? Versi tidak ada di data siklus hidup'],
};
function lifeBanner(l, canDetail = false) {
  const [cls, label] = LIFE[l.status] || LIFE.tidak_dikenal;
  const vcls = cls === 'info' ? 'warn' : cls;
  return `
    <div class="life ${cls}">
      <div class="life-head">
        <span class="badge ${cls}">${esc(label)}</span>
        <span class="life-series">${esc(l.vendor)} ${esc(l.series)}${l.lts ? ' <span class="badge acc">LTS</span>' : ''}</span>
        <span class="spacer"></span>
        <span class="small muted" title="0 = aman, 100 = harus segera">Urgensi upgrade <b>${l.urgency}</b>/100</span>
      </div>
      <div class="meter ${vcls}" role="meter" aria-valuemin="0" aria-valuemax="100" aria-valuenow="${l.urgency}"><i style="width:${l.urgency}%"></i></div>
      <div class="life-title">${esc(l.headline)}</div>
      <ul class="small">${l.reasons.map((x) => `<li>${esc(x)}</li>`).join('')}</ul>
      <div class="small muted">Dukungan berakhir: <b>${esc(l.eol || 'mengikuti rilis berikutnya (jangka pendek)')}</b>${l.days_left != null ? ` (${l.days_left < 0 ? fmt(-l.days_left) + ' hari lalu' : fmt(l.days_left) + ' hari lagi'})` : ''}
        · Rekomendasi: <b>${esc(l.vendor)} ${esc(l.recommended)} LTS</b> (sampai ${esc(l.recommended_eol)}) · data per ${esc(l.data_as_of)}
        ${canDetail ? ' · <a data-act="conn-detail">Lihat detail server →</a>' : ''}</div>
    </div>`;
}
const uptime = (s) => { const d = Math.floor(s / 86400), h = Math.floor((s % 86400) / 3600); return d ? `${d} hari ${h} jam` : `${h} jam ${Math.floor((s % 3600) / 60)} mnt`; };

function renderServerDetail(d, target) {
  const v = d.variables || {};
  const row = (k, val) => `<tr><td class="muted">${esc(k)}</td><td class="mono">${esc(val ?? '-')}</td></tr>`;
  const eng = d.info?.engine || (d.info?.is_mariadb ? 'mariadb' : 'mysql');
  const isMysql = eng === 'mariadb' || eng === 'mysql';
  const isPg = eng === 'postgres';
  const isSq = eng === 'sqlite';
  target.innerHTML = `
    <div class="card inner">
      <h2>Detail server ${engineBadge({ engine: eng })}</h2>
      ${d.lifecycle ? lifeBanner(d.lifecycle) : ''}
      <div class="stats">
        <div class="stat"><div class="k">Versi</div><div class="v">${esc(d.info.major + '.' + d.info.minor + '.' + d.info.patch)}</div><div class="small muted">${esc(d.info.version)}</div></div>
        ${isSq ? '' : `<div class="stat"><div class="k">Aktif sejak</div><div class="v small">${uptime(d.uptime_s)}</div><div class="small muted">${fmt(d.threads_connected)} koneksi aktif</div></div>`}
        <div class="stat"><div class="k">${isPg ? 'Schema' : 'Database'}</div><div class="v">${fmt(d.databases.length)}</div></div>
        <div class="stat"><div class="k">Tabel</div><div class="v">${fmt(d.total_tables)}</div></div>
        <div class="stat"><div class="k">Ukuran data</div><div class="v">${bytes(d.total_size)}</div></div>
      </div>
      <div class="small"><b>Engine:</b> ${d.engines.map(([e, n]) => `<span class="badge ${['InnoDB', 'PostgreSQL', 'SQLite'].includes(e) ? 'ok' : 'warn'}">${esc(e || '?')} ${fmt(n)}</span>`).join(' ') || '-'}</div>
      <h3>Temuan</h3>
      ${issuesView(d.findings)}
      ${d.upgrade_steps?.length ? `<h3>Langkah upgrade (dilakukan mandiri)</h3>
      <p class="hint">Aplikasi ini tidak mengganti versi server — itu dilakukan admin di mesin server.${isMysql ? ' Aplikasi membantu <b>audit</b>, <b>memindahkan data tanpa rusak</b> ke server versi baru, dan <b>membuktikan hasilnya identik</b>.' : ''}</p>
      <ol class="small steps-list">${d.upgrade_steps.map((x) => `<li>${esc(x)}</li>`).join('')}</ol>` : ''}
      ${!isSq ? `<div class="actions tight" style="margin-top:8px">
        <button class="btn small primary" type="button" data-provision-engine="${esc(eng)}">🚀 Siapkan Server Tujuan LTS…</button>
        ${isMysql ? '<button class="btn small" data-view-link="audit">Audit Upgrade →</button><button class="btn small" data-view-link="clone">Clone Database →</button>' : ''}
      </div>` : ''}
      <h3>${isPg ? 'Schema' : 'Database'}</h3>
      <div class="table-wrap" style="max-height:320px"><table>
        <thead><tr><th>${isPg ? 'Schema' : 'Database'}</th><th>Charset</th><th>Tabel</th>${isMysql ? '<th>Non-InnoDB</th>' : ''}<th>~Baris</th><th>Ukuran</th><th>View</th>${isMysql ? '<th>Routine</th><th>Trigger</th><th>Event</th>' : ''}</tr></thead>
        <tbody>${d.databases.map((x) => `<tr>
          <td class="mono">${esc(x.name)}</td><td class="small">${esc(x.charset)}</td><td class="num">${fmt(x.tables)}</td>
          ${isMysql ? `<td class="num">${x.non_innodb ? `<span class="badge warn">${fmt(x.non_innodb)}</span>` : '0'}</td>` : ''}
          <td class="num">${fmt(x.rows_estimate)}</td><td class="num">${bytes(x.size_bytes)}</td>
          <td class="num">${fmt(x.views)}</td>${isMysql ? `<td class="num">${fmt(x.routines)}</td><td class="num">${fmt(x.triggers)}</td><td class="num">${fmt(x.events)}</td>` : ''}</tr>`).join('') || '<tr><td colspan="10" class="muted">Tidak ada database.</td></tr>'}</tbody>
      </table></div>
      <h3>${isSq ? 'Pragma & file' : 'Variabel server'}</h3>
      <div class="table-wrap" style="max-height:260px"><table><tbody>
        ${isMysql ? row('sql_mode', d.info.sql_mode || '(kosong — non-strict)') : ''}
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
    $('conn-detail').innerHTML = '<div class="card muted" style="margin-top:12px">Membaca detail server…</div>';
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
  if (!(await dialog({ title: 'Hapus koneksi?', body: `<p>Profil <b>${esc(c.name)}</b> dan passwordnya di Keychain akan dihapus. <b>Database di server tidak terpengaruh.</b></p>`, yes: 'Hapus', danger: true }))) return;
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
    if (added.length) parts.push(`+${fmt(added.length)} tabel baru (${list(added)})`);
    if (removed.length) parts.push(`${fmt(removed.length)} tabel hilang (${list(removed)})`);
    if (dbDiff.added.length) parts.push(`+${fmt(dbDiff.added.length)} database baru (${list(dbDiff.added)})`);
    if (dbDiff.removed.length || goneDbs.length) parts.push(`database hilang: ${list([...new Set([...dbDiff.removed, ...goneDbs])])}`);
    const what = dbName ? `database ${dbName} (${fmt(tableCount)} tabel)` : `${fmt(freshDbs.length)} database`;
    toast(parts.length ? `${name} disegarkan: ${parts.join(' · ')}.` : `${name} disegarkan: tidak ada perubahan (${what}).`, parts.length ? 'ok' : 'info');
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
const ISSUE_HELP = {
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
  const labels = { error: 'ERROR', warn: 'PERINGATAN', info: 'INFO' };
  setTimeout(() => {
    $$(`.filters[data-for="${id}"] .btn`).forEach((b) => b.onclick = () => {
      b.parentElement.querySelectorAll('.btn').forEach((x) => x.classList.toggle('on', x === b));
      $$(`#${id} .issue-wrap`).forEach((el) => el.hidden = b.dataset.f !== 'all' && el.dataset.l !== b.dataset.f);
    });
    if (!onFix) return;
    $$(`#${id} .fix-toggle`).forEach((b) => b.onclick = () => {
      const panel = b.closest('.issue-wrap').querySelector('.fix-panel');
      panel.hidden = !panel.hidden;
      b.textContent = panel.hidden ? 'Perbaiki ▾' : 'Perbaiki ▴';
    });
    $$(`#${id} [data-fix]`).forEach((b) => b.onclick = () => onFix(issues[Number(b.dataset.n)], b.dataset.fix, b));
    $$(`#${id} [data-goto]`).forEach((b) => b.onclick = () => onGoto?.(b.dataset.goto));
  });
  if (!issues.length) return '<div class="muted small">Tidak ada temuan.</div>';
  return `
    <div class="filters" data-for="${id}">
      <button class="btn small on" data-f="all">Semua (${issues.length})</button>
      ${counts.error ? `<button class="btn small" data-f="error">Error (${counts.error})</button>` : ''}
      ${counts.warn ? `<button class="btn small" data-f="warn">Peringatan (${counts.warn})</button>` : ''}
      ${counts.info ? `<button class="btn small" data-f="info">Info (${counts.info})</button>` : ''}
    </div>
    <div class="issues" id="${id}">${issues.map((i, n) => {
      const extra = i.category === 'lewati' ? [{ id: 'export_skipped', label: 'Simpan daftar baris (CSV)…' }, { id: 'skip_off', label: 'Batalkan lewati baris' }] : [];
      const fixes = [...(i.fixes || []), ...extra];
      const help = ISSUE_HELP[i.category];
      const fixable = onFix && i.level !== 'info' && (fixes.length || help || i.target);
      return `<div class="issue-wrap" data-l="${i.level}">
      <div class="issue ${i.level}" data-l="${i.level}">
        <span class="badge ${i.level}">${labels[i.level]}</span>
        <span class="cat">${esc(i.category)}</span>
        <span><span class="obj">${esc(i.object)}</span> — ${esc(i.message)}</span>
        ${fixable ? '<button class="btn small ghost fix-toggle" type="button">Perbaiki ▾</button>' : ''}
      </div>
      ${fixable ? `<div class="fix-panel" hidden>
        ${help ? `<p class="hint"><b>Apa artinya:</b> ${esc(help)}</p>` : ''}
        <div class="actions tight">
          ${fixes.map((f) => `<button class="btn small ${f.id === 'skip_rows' ? 'danger ghost' : ''}" type="button" data-fix="${esc(f.id)}" data-n="${n}">${esc(f.label)}</button>`).join('')}
          ${i.target ? `<button class="btn small ghost" type="button" data-goto="${esc(i.target)}">Ke kolom ini</button>` : ''}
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
      el.innerHTML = '<div class="muted small pad">Memuat database…</div>';
      const dbs = await getDbs(srcConn);
      const selected = db ? (dbs.includes(db) ? [db] : []) : (el._cl?.values() || []);
      checklist(el, dbs.map((d) => ({ value: d, label: d })), { placeholder: 'Cari database…', selected });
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
  el.innerHTML = '<div class="muted small pad">Memuat database…</div>';
  const dbs = await getDbs($('audit-src').value);
  checklist(el, dbs.map((d) => ({ value: d, label: d })), { placeholder: 'Cari database…' });
}));

onConnRefresh(async (connId) => {
  if ($('audit-src').value !== connId) return;
  const keep = $('audit-dbs')._cl?.values() || [];
  const dbs = await getDbs(connId);
  checklist($('audit-dbs'), dbs.map((d) => ({ value: d, label: d })), { placeholder: 'Cari database…', selected: keep });
});

function renderAudit(r, target) {
  const [ne, nw, ni] = r.counts;
  const cls = ne ? 'err' : nw ? 'warn' : 'ok';
  target.innerHTML = `
    <div class="card">
      <div class="verdict ${cls}">
        <div class="big">${ne ? 'Ada masalah yang memblokir upgrade' : nw ? 'Bisa di-upgrade dengan beberapa penyesuaian' : 'Siap di-upgrade'}</div>
        <div class="detail">${ne} error · ${nw} peringatan · ${ni} info</div>
      </div>
      <div class="stats">
        <div class="stat"><div class="k">Sumber</div><div class="v">${esc(r.source.major + '.' + r.source.minor + '.' + r.source.patch)}</div><div class="small muted">${esc(r.source.version)}</div></div>
        ${r.target ? `<div class="stat"><div class="k">Tujuan</div><div class="v">${esc(r.target.major + '.' + r.target.minor + '.' + r.target.patch)}</div><div class="small muted">${esc(r.target.version)}</div></div>` : ''}
        <div class="stat"><div class="k">Database</div><div class="v">${r.databases.length}</div></div>
        <div class="stat"><div class="k">Tabel</div><div class="v">${fmt(r.databases.reduce((a, d) => a + d.tables, 0))}</div></div>
        <div class="stat"><div class="k">Ukuran</div><div class="v">${bytes(r.databases.reduce((a, d) => a + d.size_bytes, 0))}</div></div>
      </div>
      <h3>Ringkasan per database</h3>
      <div class="table-wrap" style="max-height:300px"><table>
        <thead><tr><th>Database</th><th>Tabel</th><th>Engine</th><th>~Baris</th><th>Ukuran</th><th>View</th><th>Routine</th><th>Trigger</th><th>Event</th></tr></thead>
        <tbody>${r.databases.map((d) => `<tr>
          <td class="mono">${esc(d.name)}</td><td class="num">${d.tables}</td>
          <td>${d.engines.map(([e, n]) => `<span class="badge ${e === 'InnoDB' ? 'ok' : 'warn'}">${esc(e)} ${n}</span>`).join(' ')}</td>
          <td class="num">${fmt(d.rows_estimate)}</td><td class="num">${bytes(d.size_bytes)}</td><td class="num">${d.views}</td><td class="num">${d.routines}</td><td class="num">${d.triggers}</td><td class="num">${d.events}</td></tr>`).join('')}</tbody>
      </table></div>
      <h3>Temuan <a class="small" data-goto-help="audit">apa artinya?</a></h3>
      ${issuesView(r.issues)}
      <p class="hint" style="margin-top:10px">Laporan: <span class="mono">${esc(r.report_path || '-')}</span></p>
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
  if (!$('audit-src').value) throw 'Pilih server sumber dulu.';
  const dbs = $('audit-dbs')._cl?.values() || [];
  $('audit-result').innerHTML = '<div class="card muted">Menjalankan audit… (bisa beberapa detik untuk server dengan banyak tabel)</div>';
  try {
    const r = await api('audit_upgrade', { srcConn: $('audit-src').value, dbs, tgtConn: $('audit-tgt').value || null });
    renderAudit(r, $('audit-result'));
  } catch (err) { $('audit-result').innerHTML = ''; throw err; }
});

/* ------------------------------------------------------------- Clone */
$('clone-src').addEventListener('change', safe(async () => { await fillDbSelect($('clone-src'), $('clone-src-db')); await cloneDbChanged(); }));
$('clone-src-db').addEventListener('change', safe(cloneDbChanged));

async function cloneDbChanged({ selected = [] } = {}) {
  const el = $('clone-tables');
  if (!$('clone-src-db').value) { el.innerHTML = '<div class="muted small pad">Pilih database sumber dulu.</div>'; return; }
  el.innerHTML = '<div class="muted small pad">Memuat tabel…</div>';
  const base = (await getTables($('clone-src').value, $('clone-src-db').value)).filter((t) => t.table_type === 'BASE TABLE');
  checklist(el, base.map((t) => ({ value: t.name, label: t.name, hint: `${t.engine} · ~${fmt(t.rows_estimate)}` })), { placeholder: 'Cari tabel…', selected });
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
  };
  if (!spec.src_conn || !spec.src_db) return fail('Pilih koneksi & database sumber.');
  if (!spec.tgt_conn || !spec.tgt_db) return fail('Pilih koneksi tujuan & isi nama database tujuan.');
  if (spec.src_conn === spec.tgt_conn && spec.src_db === spec.tgt_db) return fail('Sumber dan tujuan tidak boleh database yang sama.');
  const src = conns.find((c) => c.id === spec.src_conn), tgt = conns.find((c) => c.id === spec.tgt_conn);
  const drop = spec.existing === 'drop';
  const ok = await dialog({
    title: 'Mulai clone database?',
    body: `<ul>
      <li>Dari <b>${esc(src.name)}</b> · <span class="mono">${esc(spec.src_db)}</span> <span class="badge ok">hanya dibaca</span></li>
      <li>Ke <b>${esc(tgt.name)}</b> · <span class="mono">${esc(spec.tgt_db)}</span></li>
      <li>${spec.tables.length ? fmt(spec.tables.length) : 'Semua'} tabel · tiap tabel 1 transaksi + verifikasi checksum</li>
      ${spec.copy_objects ? '<li>View, routine, trigger &amp; event disalin setelah data selesai (event dibuat nonaktif)</li>' : ''}
      ${drop ? '<li class="danger-text"><b>Tabel bernama sama di tujuan akan di-DROP (dihapus permanen).</b></li>' : '<li>Tabel yang sudah ada di tujuan dilewati.</li>'}
    </ul>`,
    ack: drop ? `Saya paham tabel di ${spec.tgt_db} yang bernama sama akan dihapus permanen.` : null,
    yes: 'Mulai Clone', danger: drop,
  });
  if (!ok) return;
  spec.confirm_drop = drop;
  showProgress('Clone database…');
  try {
    const r = await api('run_clone', { spec });
    renderClone(r, $('clone-result'));
    delete cache.dbs[spec.tgt_conn];
    dropTableCache(spec.tgt_conn, spec.tgt_db);
    toast(r.ok ? 'Clone selesai.' : 'Clone selesai dengan masalah — lihat hasil.', r.ok ? 'ok' : 'err');
  } catch (e) { fail(e); }
  finally { hideProgress(); }
};

function verdictClass(v) {
  if (v === 'TERVERIFIKASI') return 'ok';
  if (['TERVERIFIKASI_KONVERSI', 'JUMLAH_SAJA', 'DIBATALKAN'].includes(v)) return 'warn';
  return 'err';
}
const verdictLabel = {
  TERVERIFIKASI: 'Terverifikasi identik', TERVERIFIKASI_KONVERSI: 'Cocok (dengan konversi tipe)',
  JUMLAH_SAJA: 'Jumlah baris cocok', TIDAK_COCOK: 'TIDAK COCOK', GAGAL: 'Gagal', DIBATALKAN: 'Dibatalkan',
};

function renderClone(r, target) {
  const st = (s) => s === 'ok' ? 'ok' : s === 'dilewati' ? 'info' : s === 'peringatan' ? 'warn' : 'err';
  const objs = r.objects || [];
  const what = r.kind === 'merge' ? 'Penggabungan' : 'Clone';
  // Gabung: tampilkan asal objek di bawah nama tujuannya.
  const nm = (t) => `${esc(t.table)}${t.source ? `<div class="hint">dari ${esc(t.source)}</div>` : ''}`;
  target.innerHTML = `
    <div class="card">
      <div class="verdict ${r.ok ? 'ok' : 'err'}">
        <div class="big">${r.ok ? `✓ ${what} selesai` : `${what} selesai dengan masalah`}</div>
        <div class="detail">${esc(r.summary)} · ${dur(r.duration_ms)}</div>
      </div>
      ${r.issues.length ? issuesView(r.issues) : ''}
      <h3>Tabel</h3>
      <div class="table-wrap"><table>
        <thead><tr><th>Tabel</th><th>Status</th><th>Baris</th><th>Verifikasi</th><th>Keterangan</th></tr></thead>
        <tbody>${r.tables.map((t) => `<tr>
          <td class="mono">${nm(t)}</td>
          <td><span class="badge ${st(t.status)}">${esc(t.status.toUpperCase())}</span></td>
          <td class="num">${fmt(t.rows)}</td>
          <td>${t.verdict ? `<span class="badge ${verdictClass(t.verdict)}">${esc(verdictLabel[t.verdict] || t.verdict)}</span>` : ''}</td>
          <td class="small" style="white-space:pre-wrap">${esc(t.message)}</td></tr>`).join('') || '<tr><td colspan="5" class="muted">Tidak ada tabel.</td></tr>'}</tbody>
      </table></div>
      ${r.foreign_keys.length ? `<h3>Foreign key</h3>
      <div class="table-wrap"><table>
        <thead><tr><th>Tabel</th><th>Status</th><th>Constraint</th><th>Keterangan</th></tr></thead>
        <tbody>${r.foreign_keys.map((t) => `<tr><td class="mono">${esc(t.table)}</td>
          <td><span class="badge ${st(t.status)}">${esc(t.status.toUpperCase())}</span></td>
          <td class="mono">${esc(t.ddl)}</td><td class="small">${esc(t.message)}</td></tr>`).join('')}</tbody>
      </table></div>` : ''}
      ${objs.length ? `<h3>View, routine, trigger &amp; event</h3>
      <div class="table-wrap"><table>
        <thead><tr><th>Jenis</th><th>Nama</th><th>Status</th><th>Keterangan</th></tr></thead>
        <tbody>${objs.map((t) => `<tr><td><span class="badge">${esc(t.verdict)}</span></td><td class="mono">${nm(t)}</td>
          <td><span class="badge ${st(t.status)}">${esc(t.status.toUpperCase())}</span></td>
          <td class="small" style="white-space:pre-wrap" title="${esc(t.ddl)}">${esc(t.message)}</td></tr>`).join('')}</tbody>
      </table></div>` : ''}
      <p class="hint" style="margin-top:10px">Laporan: <span class="mono">${esc(r.report_path || '-')}</span></p>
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
  if (!mg.dbs.length) { el.innerHTML = '<div class="muted small pad">Pilih koneksi sumber dulu.</div>'; return; }
  const sel = mergeSelected();
  for (const d of sel) if (!mg.rows[d].edited) mg.rows[d].prefix = mergeDefaultPrefix(d, sel);
  const qv = (el.querySelector('.cl-head input')?.value || '').toLowerCase();
  if (!el.querySelector('.cl-head')) {
    el.innerHTML = `<div class="cl-head"><input placeholder="Cari database…"><span class="cl-count"></span></div><div class="cl-body"></div>`;
    el.querySelector('.cl-head input').addEventListener('input', mergeRender);
  }
  const vis = mg.dbs.filter((d) => !qv || d.toLowerCase().includes(qv));
  el.querySelector('.cl-body').innerHTML = vis.map((d) => {
    const r = mg.rows[d];
    return `<div class="merge-row" data-db="${esc(d)}">
      <label class="check" title="${esc(d)}"><input type="checkbox" ${r.on ? 'checked' : ''}> ${esc(d)}</label>
      <input class="merge-prefix mono" value="${esc(r.on ? r.prefix : '')}" placeholder="${r.on ? '(tanpa prefix)' : ''}" ${r.on ? '' : 'disabled'} aria-label="Prefix untuk ${esc(d)}">
    </div>`;
  }).join('') || '<div class="muted small pad">Tidak ada database.</div>';
  el.querySelector('.cl-count').textContent = `${fmt(sel.length)} dari ${fmt(mg.dbs.length)} database dipilih`;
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

$('merge-src').addEventListener('change', safe(async () => {
  mg.dbs = [];
  mg.rows = {};
  $('merge-dbs').innerHTML = '';
  if ($('merge-src').value) {
    $('merge-dbs').innerHTML = '<div class="muted small pad">Memuat database…</div>';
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
  if (!spec.src_conn) throw 'Pilih koneksi sumber.';
  if (spec.sources.length < 1) throw 'Centang minimal satu database sumber.';
  if (!spec.tgt_conn || !spec.tgt_db) throw 'Pilih koneksi tujuan & isi nama database tujuan.';
  if (spec.src_conn === spec.tgt_conn && spec.sources.some((s) => s.db === spec.tgt_db)) throw 'Database tujuan tidak boleh salah satu database sumber di server yang sama.';
  const bad = spec.sources.find((s) => !/^[A-Za-z0-9_$]*$/.test(s.prefix));
  if (bad) throw `Prefix "${bad.prefix}" untuk ${bad.db} hanya boleh huruf, angka, _ atau $.`;
}

function renderMergePlan(p, target) {
  const act = { buat: ['ok', 'BUAT'], lewati: ['info', 'LEWATI'], drop: ['err', 'DROP & BUAT'], bentrok: ['err', 'BENTROK'] };
  // Bentrok dulu agar terlihat walau daftarnya panjang.
  const items = [...p.items].sort((a, b) => (a.action === 'bentrok' ? 0 : 1) - (b.action === 'bentrok' ? 0 : 1));
  const n = (k) => p.items.filter((i) => i.kind === 'TABLE' && i.action === k).length;
  target.innerHTML = `
    <div class="card">
      <div class="verdict ${p.ok ? 'ok' : 'err'}">
        <div class="big">${p.ok ? '✓ Pemetaan siap' : 'Ada bentrok — perbaiki prefix dulu'}</div>
        <div class="detail">${fmt(p.items.length)} objek · tabel: ${fmt(n('buat'))} dibuat, ${fmt(n('lewati'))} dilewati, ${fmt(n('drop'))} di-DROP, ${fmt(n('bentrok'))} bentrok</div>
      </div>
      ${p.issues.length ? issuesView(p.issues) : ''}
      <h3>Pemetaan nama</h3>
      <div class="table-wrap" style="max-height:360px"><table>
        <thead><tr><th>Jenis</th><th>Asal</th><th>Nama tujuan</th><th>Aksi</th></tr></thead>
        <tbody>${items.map((i) => `<tr><td><span class="badge">${esc(i.kind)}</span></td>
          <td class="mono">${esc(i.src_db)}.${esc(i.name)}</td><td class="mono">${esc(i.tgt_name)}</td>
          <td><span class="badge ${act[i.action]?.[0] || ''}">${esc(act[i.action]?.[1] || i.action)}</span></td></tr>`).join('')
          || '<tr><td colspan="4" class="muted">Tidak ada objek.</td></tr>'}</tbody>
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
  if (!plan.ok) return fail('Ada bentrok nama atau nama terlalu panjang — lihat pratinjau, lalu ubah prefix.');
  const src = conns.find((c) => c.id === spec.src_conn), tgt = conns.find((c) => c.id === spec.tgt_conn);
  const drop = spec.existing === 'drop';
  const tables = plan.items.filter((i) => i.kind === 'TABLE');
  const ok = await dialog({
    title: 'Mulai gabung database?',
    body: `<ul>
      <li>Dari <b>${esc(src.name)}</b> · ${spec.sources.map((s) => `<span class="mono">${esc(s.db)}</span> → <span class="mono">${esc(s.prefix || '(tanpa prefix)')}</span>`).join(', ')} <span class="badge ok">hanya dibaca</span></li>
      <li>Ke <b>${esc(tgt.name)}</b> · <span class="mono">${esc(spec.tgt_db)}</span></li>
      <li>${fmt(tables.length)} tabel · tiap tabel 1 transaksi + verifikasi checksum · FK dipasang setelah semua data masuk</li>
      ${spec.copy_objects ? '<li>View, routine, trigger &amp; event diberi prefix dan disalin setelah data selesai (event dibuat nonaktif)</li>' : ''}
      ${drop ? '<li class="danger-text"><b>Tabel bernama sama di tujuan akan di-DROP (dihapus permanen).</b></li>' : '<li>Tabel yang sudah ada di tujuan dilewati.</li>'}
    </ul>`,
    ack: drop ? `Saya paham tabel di ${spec.tgt_db} yang bernama sama akan dihapus permanen.` : null,
    yes: 'Mulai Gabung', danger: drop,
  });
  if (!ok) return;
  spec.confirm_drop = drop;
  showProgress('Gabung database…');
  try {
    const r = await api('run_merge', { spec });
    $('merge-plan').innerHTML = '';
    renderClone(r, $('merge-result'));
    delete cache.dbs[spec.tgt_conn];
    dropTableCache(spec.tgt_conn, spec.tgt_db);
    toast(r.ok ? 'Penggabungan selesai.' : 'Penggabungan selesai dengan masalah — lihat hasil.', r.ok ? 'ok' : 'err');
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
const TRANSFORMS = [
  ['trim', 'Hapus spasi tepi (TRIM)'],
  ['null_if_empty', 'Teks kosong → NULL'],
  ['zero_date_null', 'Tanggal 0000-00-00 → NULL'],
  ['strip_html', 'Hapus tag HTML'],
  ['upper', 'HURUF BESAR'],
  ['lower', 'huruf kecil'],
  ['digits_only', 'Hapus selain angka (mis. NIK)'],
  ['bool_to_01', 'Boolean teks (Y/N, Ya/Tidak, true/false → 1/0)'],
  ['mmyyyy_to_yyyymm', 'MMYYYY → YYYYMM (032025 → 202503)'],
  ['yyyymm_to_mmyyyy', 'YYYYMM → MMYYYY (202503 → 032025)'],
  ['truncate_len', 'Potong sesuai panjang kolom (LEFT)'],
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
    const tblOpts = '<option value="">— pilih tabel join —</option>' + srcTables.map((t) =>
      `<option value="${esc(t)}" ${t === j.table ? 'selected' : ''}>${esc(t)}</option>`).join('');
    const leftOpts = (sel) => '<option value="">— kolom kiri (s) —</option>' + leftCols.map((c) =>
      `<option value="${esc(c.name)}" ${c.name === sel ? 'selected' : ''}>${esc(c.name)} (${esc(c.col_type)})</option>`).join('');
    const rightOpts = (sel) => '<option value="">— kolom kanan —</option>' + rightCols.map((c) =>
      `<option value="${esc(c.name)}" ${c.name === sel ? 'selected' : ''}>${esc(c.name)} (${esc(c.col_type)})</option>`).join('');
    return `<div class="tr-join-row" data-ji="${idx}">
      <div class="tr-join-top">
        <select data-ji="${idx}" data-jk="kind">
          <option value="LEFT" ${j.kind !== 'INNER' ? 'selected' : ''}>LEFT JOIN (full data utama)</option>
          <option value="INNER" ${j.kind === 'INNER' ? 'selected' : ''}>INNER JOIN (hanya yang cocok)</option>
        </select>
        <select data-ji="${idx}" data-jk="table">${tblOpts}</select>
        <span class="hint">AS</span>
        <input class="tr-join-alias" data-ji="${idx}" data-jk="alias" value="${esc(j.alias)}" placeholder="j1" maxlength="32" title="Alias tabel join (contoh: j1, j2)">
        <label class="check small" title="Cocokkan kunci tanpa peka spasi tepi dan huruf besar/kecil"><input type="checkbox" data-ji="${idx}" data-jk="loose" ${j.loose ? 'checked' : ''}> Abaikan spasi &amp; huruf</label>
        <span class="spacer"></span>
        <button class="btn small ghost" type="button" data-ji="${idx}" data-jk="add-on">+ kunci ON</button>
        <button class="btn small danger ghost" type="button" data-ji="${idx}" data-jk="rm-join" title="Hapus JOIN ini">✕</button>
      </div>
      <div class="tr-join-on-list">
        ${onPairs.map((p, oi) => `<div class="tr-join-on-row">
          <span class="hint mono">${oi === 0 ? 'ON' : 'AND'}</span>
          <select data-ji="${idx}" data-oi="${oi}" data-jk="on-left">${leftOpts(p.left)}</select>
          <span class="hint">=</span>
          <select data-ji="${idx}" data-oi="${oi}" data-jk="on-right">${rightOpts(p.right)}</select>
          ${onPairs.length > 1 ? `<button class="btn small ghost" type="button" data-ji="${idx}" data-oi="${oi}" data-jk="rm-on" title="Hapus kunci">✕</button>` : ''}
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
    toast('Pemetaan terakhir untuk pasangan tabel ini dipulihkan.');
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
  if (n) toast(`${n} kolom dipetakan otomatis berdasarkan nama.`);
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

function srcOptions(selected, placeholder = '— pilih kolom —') {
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
  const chips = `<div class="chips"><span class="hint">Kolom asal</span>${m.sources.map((s, j) => `<span class="chip"><span class="ord">${j + 1}.</span>${esc(s)}<button ${a} data-k="rm" data-j="${j}" title="Hapus">✕</button></span>`).join('')}
    <select ${a} data-k="add" style="max-width:170px">${srcOptions('', m.sources.length ? '+ kunci gabungan' : '+ pilih kolom asal')}</select></div>`;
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
    const from = j === 0 ? (m.sources.length ? m.sources.join(' + ') : 'kolom asal') : 'hasil langkah 1';
    const d = `${a} data-j="${j}"`;
    return `<div class="lk-step">
      <span class="badge">${j + 1}</span>
      <select ${d} data-k="lk-side" title="Database tempat tabel pencarian berada">
        <option value="src" ${s.side === 'src' ? 'selected' : ''}>DB asal</option>
        <option value="tgt" ${s.side === 'tgt' ? 'selected' : ''}>DB tujuan</option></select>
      <select ${d} data-k="lk-table"><option value="">— tabel —</option>${tables.map((n) => `<option value="${esc(n)}" ${n === s.table ? 'selected' : ''}>${esc(n)}</option>`).join('')}</select>
      <span class="hint">cocokkan ${esc(from)} dengan</span>
      ${s.match_cols.map((c, ci) => `<select ${d} data-k="lk-mcol" data-c="${ci}">${colOpts(c, s.table ? '— kolom —' : '(pilih tabel)')}</select>`).join('<span class="hint">+</span>')}
      <span class="hint">→ ambil</span>
      <select ${d} data-k="lk-result">${colOpts(s.result_col, '— kolom hasil —')}</select>
      ${j === 1 ? `<button class="btn small ghost" ${a} data-k="lk-rmstep" title="Hapus langkah 2">✕</button>` : ''}
    </div>`;
  }).join('');
  const canAdd = m.lookup.length === 1 && m.lookup[0].side === 'src';
  return `<div class="lk">${chips}${steps}
    ${canAdd ? `<button class="btn small ghost" ${a} data-k="lk-addstep">+ langkah 2 (mis. cari id di DB tujuan)</button>` : ''}
    <div class="inline lk-opts">
      <span class="hint">Pencocokan</span>
      <select ${a} data-k="lk-match">
        <option value="loose" ${m.match_mode !== 'exact' ? 'selected' : ''}>Abaikan spasi tepi &amp; huruf besar/kecil</option>
        <option value="exact" ${m.match_mode === 'exact' ? 'selected' : ''}>Persis</option></select>
      <label class="check small" title="Teks kosong/spasi di kolom asal dianggap NULL (tidak dicari). Nilai lain yang tidak ketemu tetap mengikuti pilihan di sebelahnya."><input type="checkbox" ${a} data-k="lk-empty" ${m.empty_as_null ? 'checked' : ''}> Nilai kosong → NULL</label>
      <span class="hint">Bila tidak ketemu</span>
      <select ${a} data-k="lk-missing">
        <option value="error" ${m.on_missing !== 'null' ? 'selected' : ''}>Blokir transfer</option>
        <option value="null" ${m.on_missing === 'null' ? 'selected' : ''} ${t.nullable ? '' : 'disabled title="Kolom tujuan NOT NULL"'}>Isi NULL</option></select>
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
      <input class="vm-from mono" ${d} data-k="vm-from" value="${esc(e.from)}" placeholder="nilai asal" title="${e.from === '' ? 'Nilai kosong' : ''}">
      <span class="hint">→</span>
      <input class="vm-to mono ${e.to === '' ? 'vm-empty' : ''}" ${d} data-k="vm-to" value="${esc(e.to ?? '')}" ${e.to === null ? 'disabled' : ''} placeholder="${e.to === null ? 'NULL' : 'nilai tujuan'}" ${members ? `list="vm-dl-${idx}"` : ''}>
      <label class="check small"><input type="checkbox" ${d} data-k="vm-null" ${e.to === null ? 'checked' : ''}> NULL</label>
      <span class="vm-count">${c != null ? fmt(c) + ' baris' : ''}</span>
      <button class="btn small ghost" ${d} data-k="vm-rm" title="Hapus baris">✕</button></div>`;
  }).join('');
  return `<div class="lk">
    <div class="inline"><span class="hint">Kolom asal</span>
      <select ${a} data-k="vm-src">${srcOptions(m.sources[0])}</select>
      <button class="btn small" ${a} data-k="vm-fetch" title="Daftar nilai yang dipakai di tabel asal beserta jumlah barisnya">Ambil nilai dari data</button></div>
    ${members ? `<datalist id="vm-dl-${idx}">${members.map((x) => `<option value="${esc(x)}"></option>`).join('')}</datalist>` : ''}
    <div class="vm-rows">${rows || '<span class="muted small">Belum ada pasangan nilai. Klik “Ambil nilai dari data” atau “+ baris”.</span>'}</div>
    <div><button class="btn small ghost" ${a} data-k="vm-add">+ baris</button></div>
    <div class="inline lk-opts">
      <span class="hint">Pencocokan</span>
      <select ${a} data-k="vm-match">
        <option value="loose" ${m.match_mode !== 'exact' ? 'selected' : ''}>Abaikan spasi tepi &amp; huruf besar/kecil</option>
        <option value="exact" ${m.match_mode === 'exact' ? 'selected' : ''}>Persis</option></select>
      <label class="check small" title="Teks kosong/spasi di kolom asal menjadi NULL tanpa perlu didaftarkan."><input type="checkbox" ${a} data-k="vm-empty-null" ${m.empty_as_null ? 'checked' : ''} ${t.nullable ? '' : 'disabled title="Kolom tujuan NOT NULL"'}> Nilai kosong → NULL</label>
      <span class="hint">Nilai tak terdaftar</span>
      <select ${a} data-k="vm-missing">
        <option value="error" ${m.on_missing === 'error' ? 'selected' : ''}>Blokir transfer</option>
        <option value="null" ${m.on_missing === 'null' ? 'selected' : ''} ${t.nullable ? '' : 'disabled title="Kolom tujuan NOT NULL"'}>Isi NULL</option>
        <option value="keep" ${m.on_missing === 'keep' ? 'selected' : ''}>Biarkan apa adanya</option></select>
    </div></div>`;
}

async function vmFetch(m, name) {
  if (!m.sources[0]) throw 'Pilih kolom asal dulu.';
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
  toast(`${fmt(m.value_map.length)} nilai diambil${nulls ? ` (+ ${fmt(nulls)} baris NULL/kosong, tidak perlu dipetakan)` : ''}${merged ? `; ${fmt(merged)} nilai digabung karena hanya beda spasi/huruf` : ''}. Isi nilai tujuan tiap baris.`);
  if (r.truncated) toast('Ada lebih dari 200 nilai berbeda — hanya 200 teratas yang ditampilkan.', 'err');
}

/** Pemetaan ganti nilai yang masih berisi nilai tujuan kosong (belum diisi) tidak boleh dijalankan diam-diam. */
function vmCheck() {
  for (const [target, m] of Object.entries(tr.map)) {
    if (m.mode === 'expr') {
      if (!(m.expr || '').trim()) throw `Kolom ${target}: ekspresi SQL belum diisi.`;
      continue;
    }
    if (m.mode === 'firstfilled') {
      if (m.ff_labels && (m.value_map || []).some((x) => x.to === '')) throw `Kolom ${target}: label untuk kolom asal "${m.value_map.find((x) => x.to === '').from}" belum diisi.`;
      continue;
    }
    if (m.mode !== 'valuemap') continue;
    const e = m.value_map.find((x) => x.to === '');
    if (e) throw `Kolom ${target}: nilai tujuan untuk "${e.from === '' ? '(kosong)' : e.from}" belum diisi. Isi nilainya, atau centang NULL.`;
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
      ${m.ff_labels ? `<span class="hint">→ label</span><input class="vm-to mono ${lbl === '' ? 'vm-empty' : ''}" ${d} data-k="ff-label" value="${esc(lbl)}" placeholder="mis. resigned" ${members ? `list="vm-dl-${idx}"` : ''}>` : ''}
      <button class="btn small ghost" ${d} data-k="ff-up" title="Naikkan prioritas" ${j === 0 ? 'disabled' : ''}>▲</button>
      <button class="btn small ghost" ${d} data-k="ff-rm" title="Hapus kolom">✕</button></div>`;
  }).join('');
  return `<div class="lk">
    <div class="inline"><span class="hint">Hasil</span>
      <select ${a} data-k="ff-out">
        <option value="value" ${!m.ff_labels ? 'selected' : ''}>Nilai kolom yang terisi (mis. tanggal)</option>
        <option value="label" ${m.ff_labels ? 'selected' : ''}>Label kolom yang terisi (mis. jenis keluar)</option></select></div>
    ${members ? `<datalist id="vm-dl-${idx}">${members.map((x) => `<option value="${esc(x)}"></option>`).join('')}</datalist>` : ''}
    <div class="vm-rows">${rows || '<span class="muted small">Pilih kolom asal berurutan; yang pertama terisi menang.</span>'}</div>
    <div class="inline"><select ${a} data-k="ff-add" style="max-width:220px">${srcOptions('', '+ tambah kolom asal')}</select>
      <span class="hint">Urutan = prioritas. Dianggap kosong: NULL, teks kosong/spasi, tanggal 0000-00-00.</span></div>
    <div class="inline lk-opts"><span class="hint">Bila lebih dari satu terisi</span>
      <select ${a} data-k="ff-conflict">
        <option value="error" ${m.on_conflict !== 'first' ? 'selected' : ''}>Blokir transfer</option>
        <option value="first" ${m.on_conflict === 'first' ? 'selected' : ''}>Pakai yang pertama</option></select></div>
    ${(m.conflict_rules || []).length ? `<div class="chips"><span class="hint">Diakui saat bentrok</span>${m.conflict_rules.map((r, j) => `<span class="chip">${esc(r.cols.join(' + '))} → <b>${esc(r.pick)}</b><button ${a} data-k="ff-rmrule" data-j="${j}" title="Hapus aturan">✕</button></span>`).join('')}</div>` : ''}
    <span class="hint">Kombinasi yang bentrok dan pilihan kolom yang diakui muncul di hasil Validasi Penuh.</span></div>`;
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
  return `<h3>Baris dengan lebih dari satu kolom terisi</h3>
    <p class="hint">Pilih kolom yang diakui untuk tiap kombinasi. Pilihan berlaku untuk semua kolom tujuan dengan kolom asal yang sama; lalu jalankan Validasi Penuh lagi.</p>
    <div class="table-wrap"><table>
      <thead><tr><th>Kolom terisi bersamaan</th><th>Baris</th><th>Kolom tujuan</th><th>Akui kolom</th><th>Contoh baris</th></tr></thead>
      <tbody>${groups.map((c, j) => `<tr>
        <td class="mono">${esc(c.cols.join(' + '))}</td>
        <td class="num">${fmt(c.rows)}</td>
        <td class="mono small">${esc(c.targets.join(', '))}</td>
        <td><select class="ff-pick" data-c="${j}">
          <option value="" ${c.pick ? '' : 'selected'}>— belum dipilih —</option>
          ${c.cols.map((x) => `<option value="${esc(x)}" ${c.pick === x ? 'selected' : ''}>${esc(x)}</option>`).join('')}</select></td>
        <td class="small"><details><summary>${fmt(c.examples.length)} contoh${c.rows > c.examples.length ? ` dari ${fmt(c.rows)}` : ''}</summary>
          <div class="mono">${c.examples.map((x) => esc(x)).join('<br>')}</div></details></td></tr>`).join('')}</tbody>
    </table></div>`;
}

function ffBindConflicts(r) {
  const groups = ffGroups(r);
  $$('#tr-result select.ff-pick').forEach((sel) => sel.addEventListener('change', () => {
    const c = groups[Number(sel.dataset.c)];
    ffSetRule(c.sources, c.cols, sel.value);
    renderMapping();
    toast(sel.value ? `${c.cols.join(' + ')} → diakui ${sel.value}. Jalankan Validasi Penuh lagi.` : 'Pilihan dihapus.');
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
    <textarea class="mono expr-input" ${a} data-k="expr" rows="2" placeholder="COALESCE(NULLIF(tg2, '0000-00-00'), tgl) atau CASE WHEN ckd = 'Y' THEN 1 ELSE 0 END">${esc(m.expr || '')}</textarea>
    <div class="inline">
      <select ${a} data-k="expr-ins" style="max-width:190px">${srcOptions('', '+ sisipkan kolom')}</select>
      <span class="hint">Boleh memakai kolom sumber lain &amp; fungsi SQL.</span>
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
      required ? '<span class="badge err">WAJIB</span>' : !t.nullable ? '<span class="badge">NOT NULL</span>' : '',
    ].join(' ');
    let srcCell;
    if (generated) srcCell = '<span class="muted small">dihitung otomatis oleh server</span>';
    else if (m.mode === 'column') srcCell = `<select data-i="${idx}" data-k="src1">${srcOptions(m.sources[0])}</select>`;
    else if (m.mode === 'concat') {
      srcCell = `<div class="chips">${m.sources.map((s, j) => `<span class="chip"><span class="ord">${j + 1}.</span>${esc(s)}<button data-i="${idx}" data-k="rm" data-j="${j}" title="Hapus">✕</button></span>`).join('')}
        <select data-i="${idx}" data-k="add" style="max-width:170px">${srcOptions('', '+ tambah kolom')}</select></div>
        <div class="inline" style="margin-top:4px"><span class="hint">Pemisah</span><input class="sep" data-i="${idx}" data-k="sep" value="${esc(m.separator)}" placeholder="(tanpa)"><span class="hint">mis. spasi, koma, " - "</span></div>`;
    } else if (m.mode === 'constant') srcCell = `<input data-i="${idx}" data-k="const" value="${esc(m.constant)}" placeholder="nilai yang sama untuk semua baris">`;
    else if (m.mode === 'null') srcCell = '<span class="muted">NULL</span>';
    else if (m.mode === 'expr') srcCell = exprCell(m, idx);
    else if (m.mode === 'lookup') srcCell = lkCell(m, idx, t);
    else if (m.mode === 'valuemap') srcCell = vmCell(m, idx, t);
    else if (m.mode === 'firstfilled') srcCell = ffCell(m, idx, t);
    else srcCell = `<span class="muted small">${required ? '⚠ wajib diisi — pilih sumber data' : 'tidak diisi (pakai default kolom)'}</span>`;
    // Nilai yang lebih panjang dari kolom tujuan → NULL / potong sesuai kapasitas kolom.
    const tfList = m.transforms || [];
    const isTrunc = m.on_overflow === 'truncate' || tfList.includes('truncate_len');
    const ovCan = isMapped && m.mode !== 'null' && m.mode !== 'lookup' && ['str', 'bin'].includes(t.class) && t.max_len;
    const ovCell = ovCan
      ? (t.nullable
        ? `<label class="check small" title="Nilai yang lebih panjang dari ${t.max_len} karakter diisi NULL (tidak dipotong) dan dicatat sebagai peringatan dengan contoh barisnya."><input type="checkbox" data-i="${idx}" data-k="overflow" ${m.on_overflow === 'null' ? 'checked' : ''}> &gt; ${t.max_len} karakter → NULL</label>`
        : '')
        + `<label class="check small" title="Nilai yang lebih panjang dari ${t.max_len} karakter dipotong menjadi ${t.max_len} karakter dan dicatat sebagai peringatan dengan contoh barisnya."><input type="checkbox" data-i="${idx}" data-k="overflow-trunc" ${isTrunc ? 'checked' : ''}> &gt; ${t.max_len} karakter → potong (${t.max_len})</label>`
      : '';
    const tfCount = tfList.filter((x) => x !== 'truncate_len').length + (isTrunc ? 1 : 0);
    const tfCell = isMapped && m.mode !== 'null' && m.mode !== 'valuemap' && m.mode !== 'firstfilled' ? `<details class="tf"><summary>${tfCount ? tfCount + ' aktif' : '+ tambah'} ▾</summary>
      ${TRANSFORMS.filter(([k]) => k !== 'truncate_len' || ovCan).map(([k, l]) => `<label class="check"><input type="checkbox" data-i="${idx}" data-k="tf" value="${k}" ${tfList.includes(k) || (k === 'truncate_len' && isTrunc) ? 'checked' : ''}> ${l}</label>`).join('')}</details>` : '';
    const iss = tr.issueCols[t.name];
    const issCls = iss === 'error' ? 'has-error' : iss === 'warn' ? 'has-issue' : '';
    return `<tr class="${isMapped ? '' : 'unmapped'} ${required ? 'required' : ''} ${issCls}" data-name="${esc(t.name)}">
      <td><div class="colname">${esc(t.name)}</div><div class="coltype">${esc(t.col_type)}</div><div>${badges}</div></td>
      <td>${generated ? '' : `<select data-i="${idx}" data-k="mode">
        <option value="" ${!m.mode ? 'selected' : ''}>Lewati</option>
        <option value="column" ${m.mode === 'column' ? 'selected' : ''}>1 kolom</option>
        <option value="concat" ${m.mode === 'concat' ? 'selected' : ''}>Gabung multi-kolom</option>
        <option value="constant" ${m.mode === 'constant' ? 'selected' : ''}>Nilai tetap</option>
        <option value="null" ${m.mode === 'null' ? 'selected' : ''}>NULL</option>
        <option value="expr" ${m.mode === 'expr' ? 'selected' : ''}>Ekspresi SQL</option>
        <option value="lookup" ${m.mode === 'lookup' ? 'selected' : ''}>Lookup (cari id/nilai)</option>
        <option value="valuemap" ${m.mode === 'valuemap' ? 'selected' : ''}>Ganti nilai (kode → nilai)</option>
        <option value="firstfilled" ${m.mode === 'firstfilled' ? 'selected' : ''}>Pilih kolom terisi pertama</option>
      </select>`}</td>
      <td>${srcCell}</td>
      <td>${tfCell}${ovCell}${m.if_null != null ? `<span class="chip" title="Nilai pengganti bila hasil pemetaan NULL (atau kosong/0000-00-00 pada kolom tanggal)">∅ bila kosong → <span class="mono">${esc(m.if_null === '' ? "''" : m.if_null)}</span><button data-i="${idx}" data-k="ifnull-off" title="Hapus nilai pengganti">✕</button></span>` : ''}${m.skip_bad ? `<span class="chip skip-chip" title="Baris yang akan gagal di kolom ini tidak dimigrasikan">↷ lewati baris bermasalah<button data-i="${idx}" data-k="skip-off" title="Matikan">✕</button></span>` : ''}</td></tr>`;
  }).join('');
  enhanceNames(body, 'select[data-k="src1"]');
  enhanceNames(body, 'select[data-k="add"], select[data-k="ff-add"], select[data-k="vm-src"], select[data-k="expr-ins"]', 190);
  enhanceNames(body, 'select[data-k="lk-table"]', 170);
  enhanceNames(body, 'select[data-k="lk-mcol"], select[data-k="lk-result"]', 150);
  $('tr-map-summary').innerHTML = `<span class="badge ${missing ? 'err' : 'ok'}">${mapped} dari ${tr.tgtCols.length} kolom dipetakan</span> ${missing ? `<span class="danger-text">${missing} kolom wajib belum diisi</span>` : ''}`;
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
    el.closest('details').querySelector('summary').textContent = (sum ? sum + ' aktif' : '+ tambah') + ' ▾';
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
    st.innerHTML = `<span class="badge ok">✓ Siap transfer (${fmt(lastPreflight.rows)} baris)</span>`;
  } else if (missing) {
    st.innerHTML = `<span class="danger-text"><b>${missing}</b> kolom wajib belum diisi</span> · ${mapped}/${tr.tgtCols.length} dipetakan`;
  } else {
    st.innerHTML = `<span class="muted">${mapped}/${tr.tgtCols.length} kolom dipetakan · klik Validasi Penuh untuk menjalankan</span>`;
  }
}

async function trLoadSavedList() {
  tr.saved = await api('transfer_saved_list');
  const sel = $('tr-saved');
  const keep = tr.savedId && tr.saved.some((x) => x.id === tr.savedId) ? tr.savedId : '';
  if (!keep) { tr.savedId = null; tr.savedBase = ''; }
  sel.innerHTML = `<option value="">— Pilih pemetaan tersimpan (${tr.saved.length}) —</option>` +
    tr.saved.map((x) => {
      const pair = [x.src_table, x.tgt_table].filter(Boolean).join(' → ');
      const cnt = (x.mappings || []).length;
      return `<option value="${esc(x.id)}">${esc(x.name)}${pair ? ` (${esc(pair)} · ${cnt} kol)` : ''}</option>`;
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
  if (skippedTgt) notes.push(`${skippedTgt} kolom tujuan tidak ada di tabel ini`);
  if (skippedSrc) notes.push(`${skippedSrc} kolom sumber tidak ditemukan`);
  toast(`Pemetaan "${x.name}" dimuat (${applied} kolom dipetakan${notes.length ? ' · ' + notes.join(', ') : ''}).`, notes.length ? 'info' : 'ok');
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
      toast(`Tabel "${x.src_table} → ${x.tgt_table}" belum ditemukan pada koneksi aktif. Pilih tabel lalu klik "Terapkan ke Tabel Ini".`, 'err');
      return;
    }
    await trFetchCols();
    await trApplySaved(x, { keepId: true });
  } finally {
    tr.loadingSaved = false;
  }
}

async function trSave(asNew = false) {
  if (!$('tr-src-table').value || !$('tr-tgt-table').value) throw 'Pilih tabel sumber dan tabel tujuan terlebih dahulu.';
  const spec = buildSpec();
  if (!spec.mappings.length) throw 'Belum ada kolom yang dipetakan untuk disimpan.';
  const existing = !asNew && tr.savedId ? tr.saved.find((x) => x.id === tr.savedId) : null;
  const defName = existing
    ? existing.name
    : (asNew && tr.savedId ? (tr.saved.find((x) => x.id === tr.savedId)?.name || `${spec.src_table} → ${spec.tgt_table}`) + ' (salinan)' : `${spec.src_table} → ${spec.tgt_table}`);
  const ok = await dialog({
    title: existing ? 'Simpan Pemetaan Kolom' : 'Simpan Pemetaan Kolom Baru',
    body: `<label>Nama pemetaan<input id="trs-name" value="${esc(defName)}" placeholder="mis. peg_keluar → pegawai_keluar"></label>
      <p class="hint">Menyimpan konfigurasi ${fmt(spec.mappings.length)} kolom (${esc(spec.src_db)}.${esc(spec.src_table)} → ${esc(spec.tgt_db)}.${esc(spec.tgt_table)}) beserta opsi transfer di Mac ini.</p>`,
    yes: 'Simpan',
  });
  if (!ok) return;
  const name = $('trs-name').value.trim();
  if (!name) throw 'Nama pemetaan wajib diisi.';
  const payload = trSavedPayload(existing ? existing.id : '', name);
  const saved = await api('transfer_saved_save', { mapping: payload });
  tr.savedId = saved.id;
  tr.savedBase = trSnap(saved);
  await trLoadSavedList();
  toast(`Pemetaan "${saved.name}" disimpan (${saved.mappings.length} kolom).`, 'ok');
}

async function trDeleteSaved() {
  const id = $('tr-saved').value || tr.savedId;
  const x = tr.saved.find((item) => item.id === id);
  if (!x) return;
  const ok = await dialog({
    title: 'Hapus pemetaan tersimpan?',
    body: `<p>Pemetaan <b>${esc(x.name)}</b> (${esc(x.src_table)} → ${esc(x.tgt_table)}) dihapus dari daftar. Database tidak terpengaruh.</p>`,
    yes: 'Hapus',
    danger: true,
  });
  if (!ok) return;
  await api('transfer_saved_delete', { id: x.id });
  if (tr.savedId === x.id) { tr.savedId = null; tr.savedBase = ''; }
  await trLoadSavedList();
  toast(`Pemetaan "${x.name}" dihapus.`, 'info');
}

/* ------------------------------------------------------------- Bantuan perbaikan error (Validasi Penuh) */
/** Sorot baris kolom tujuan di editor pemetaan. */
function trGoto(target) {
  tr.mapFilter = 'all';
  $$('#tr-map-chips .tr-chip').forEach((b) => b.classList.toggle('active', b.dataset.mfilter === 'all'));
  $('tr-map-filter').value = '';
  trApplyMapFilter();
  const row = document.querySelector(`#tr-mapping tr[data-name="${CSS.escape(target)}"]`);
  if (!row) return toast(`Kolom ${target} tidak ditemukan di pemetaan.`, 'err');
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
  if (!m) throw `Kolom ${name} belum dipetakan.`;
  switch (id) {
    case 'skip_rows': {
      const ok = await dialog({
        title: 'Lewati baris yang bermasalah?',
        body: `<p>Baris sumber yang akan gagal di kolom <b class="mono">${esc(name)}</b>${issue.rows ? ` (${fmt(issue.rows)} baris untuk temuan ini)` : ''} <b>tidak dimigrasikan</b>. Baris lain tetap ditransfer dan diverifikasi seperti biasa.</p>
          <p class="hint">${esc(issue.message)}</p>
          <ul><li>Semua masalah di kolom ini ikut dilewati: nilai tak ketemu/tak terdaftar, terlalu panjang, NULL di kolom NOT NULL, tanggal 0000, bukan angka.</li>
          <li>Database asal tidak berubah. Jumlah dan contoh baris tampil di Validasi Penuh; daftarnya bisa disimpan sebagai CSV.</li>
          <li>Saat menjalankan transfer Anda diminta mengonfirmasi jumlah baris yang dilewati.</li></ul>`,
        yes: 'Lewati baris',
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
        title: `Isi nilai pengganti untuk ${name}`,
        body: `<p>Baris yang hasil pemetaannya <b>NULL</b>${isDate ? ', kosong, atau <code>0000-00-00</code>' : ''} pada kolom <b class="mono">${esc(name)}</b> (${esc(tc?.col_type || '')}) akan diisi dengan nilai berikut agar seluruh baris tetap dapat ditransfer:</p>
          <label>Nilai pengganti<input id="trf-val" class="mono" value="${esc(def)}" placeholder="${isDate ? '1970-01-01' : ''}"></label>
          ${isDate ? '<p class="hint">MariaDB versi baru (strict mode) menolak tanggal <code>0000-00-00</code>. Gunakan tanggal valid seperti <code>1970-01-01</code> atau <code>1900-01-01</code>.</p>' : ''}
          ${others.length ? `<label class="check"><input type="checkbox" id="trf-all" checked> Terapkan juga ke kolom ${esc(tc?.class === 'date' ? 'tanggal' : 'NOT NULL')} lain (${others.map((x) => `<span class="mono">${esc(x)}</span>`).join(', ')})</label>` : ''}`,
        yes: 'Terapkan',
      });
      if (!ok) return;
      const val = $('trf-val').value;
      if (isDate && val.trim().startsWith('0000-00-00')) throw "Tanggal '0000-00-00' ditolak MariaDB versi baru (strict mode). Gunakan tanggal valid seperti '1970-01-01' atau '1900-01-01'.";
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
      const opts = '<option value="">— tidak ada (pakai nilai default saja) —</option>' +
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
        title: `Fallback ke kolom lain untuk ${name}`,
        wide: true,
        body: `<p>Jika sumber utama (<span class="mono">${esc(curExpr)}</span>) bernilai kosong/NULL${isDate ? '/<code>0000-00-00</code>' : ''}, ambil nilainya dari kolom sumber lain atau nilai default:</p>
          <label>Kolom sumber pengganti (fallback)<select id="trfb-col">${opts}</select></label>
          <label class="check"><input type="checkbox" id="trfb-clean" checked> ${isDate ? 'Anggap tanggal <code>0000-00-00</code> dan teks kosong sebagai NULL' : 'Anggap teks kosong/spasi sebagai NULL'}</label>
          <label>Nilai default terakhir (opsional)<input id="trfb-def" class="mono" value="${esc(m.if_null ?? '')}" placeholder="${isDate ? 'mis. 1970-01-01' : tc?.class === 'num' ? 'mis. 0' : 'kosongkan bila tidak perlu'}"></label>
          <p class="hint">Pratinjau ekspresi SQL:</p><pre id="trfb-preview" class="mono small"></pre>`,
        yes: 'Terapkan',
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
      if (!fbCol && defVal === '') throw 'Pilih kolom fallback atau isi nilai default terakhir.';
      if (isDate && defVal.trim().startsWith('0000-00-00')) throw "Tanggal '0000-00-00' ditolak MariaDB versi baru (strict mode). Gunakan tanggal valid seperti '1970-01-01' atau '1900-01-01'.";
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
        title: `Ekspresi SQL kustom untuk ${name}`,
        wide: true,
        body: `<p>Tulis ekspresi SQL untuk kolom <b class="mono">${esc(name)}</b> (${esc(tc?.col_type || '')}). Boleh merujuk kolom sumber lain dan fungsi MariaDB.</p>
          <textarea id="trex-sql" class="mono expr-input" rows="4">${esc(tpl)}</textarea>
          <div class="inline" style="margin-top:6px">
            <select id="trex-ins" style="max-width:240px">${srcOptions('', '+ sisipkan kolom sumber')}</select>
            <span class="hint">Contoh: <code>COALESCE(NULLIF(tg2, '0000-00-00'), tgl)</code> · <code>CASE WHEN ckd = 'Y' THEN 1 ELSE 0 END</code></span>
          </div>`,
        yes: 'Terapkan',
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
      if (!val) throw 'Ekspresi SQL belum diisi.';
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
      toast('Nilai baru ditambahkan ke daftar. Isi nilai tujuannya, lalu jalankan Validasi Penuh lagi.', 'info');
      return;
    default: throw `Aksi ${id} tidak dikenal.`;
  }
  renderMapping();
  toast(`Perbaikan diterapkan pada ${name}. Validasi Penuh dijalankan ulang…`, 'ok');
  await preflight(true, $('tr-preview'));
}

/** Simpan daftar baris yang dilewati (opsi "lewati baris") ke CSV. */
async function trExportSkipped(spec) {
  const dir = await api('default_export_dir').catch(() => '');
  const stamp = new Date().toISOString().slice(0, 16).replace(/[-:]/g, '').replace('T', '_');
  const def = `${dir ? dir.replace(/\/$/, '') + '/' : ''}baris-dilewati_${spec.tgt_table}_${stamp}.csv`;
  const ok = await dialog({
    title: 'Simpan daftar baris yang dilewati',
    body: `<p class="hint">File CSV berisi kunci primer, kolom tujuan, alasan, dan nilai asal setiap baris yang tidak dimigrasikan (maks 100.000 baris). Berkas berisi data: simpan di tempat yang aman.</p>${trPathField('trk-path', def)}`,
    yes: 'Simpan',
    onOpen: () => {
      $('trk-path-browse').onclick = safe(async () => {
        const p = await nativeFileDialog('save', { title: 'Simpan daftar baris yang dilewati', defaultPath: $('trk-path').value, filters: [{ name: 'CSV', extensions: ['csv'] }] });
        if (p) $('trk-path').value = p;
      });
    },
  });
  if (!ok) return;
  const path = $('trk-path').value.trim();
  if (!path) throw 'Pilih lokasi file CSV.';
  let r;
  try {
    r = await api('transfer_export_skipped', { spec, path });
  } catch (e) {
    if (!/sudah ada/.test(String(e))) throw e;
    if (!(await dialog({ title: 'Timpa file?', body: `<p>${esc(String(e))} Timpa file tersebut?</p>`, yes: 'Timpa', danger: true }))) return;
    r = await api('transfer_export_skipped', { spec, path, overwrite: true });
  }
  toast(`${fmt(r.rows)} baris disimpan ke ${r.path}${r.truncated ? ' (dipotong: lebih dari 100.000 baris)' : ''}.`, 'ok');
}

/** Field path + tombol "Pilih…" (dialog file macOS) di dalam dialog ekspor/impor pemetaan. */
function trPathField(id, value) {
  return `<label>File<div class="q-row" style="margin:0"><input id="${id}" class="mono" style="flex:1" value="${esc(value)}" placeholder="/Users/…/pemetaan.json"><button type="button" class="btn ghost" id="${id}-browse">Pilih…</button></div></label>`;
}

async function trExportSaved(preselectId) {
  if (!tr.saved.length) throw 'Belum ada pemetaan tersimpan untuk diekspor.';
  const sel = preselectId ?? ($('tr-saved').value || tr.savedId);
  const dir = await api('default_export_dir').catch(() => '');
  const stamp = new Date().toISOString().slice(0, 10).replace(/-/g, '');
  const def = `${dir ? dir.replace(/\/$/, '') + '/' : ''}pemetaan-transfer_${stamp}.json`;
  const items = tr.saved.map((x) => `<label class="check" title="${esc(x.name)}"><input type="checkbox" class="trx-item" value="${esc(x.id)}" ${!sel || x.id === sel ? 'checked' : ''}> ${esc(x.name)} <span class="hint">${esc([x.src_table, x.tgt_table].filter(Boolean).join(' → '))}</span></label>`).join('');
  const ok = await dialog({
    title: 'Ekspor Pemetaan Tersimpan',
    body: `<p class="hint">Pilih pemetaan yang diekspor ke file JSON. File bisa diimpor kembali di Mac lain melalui tombol <b>Impor…</b>.</p>
      <div style="max-height:240px;overflow:auto;margin:8px 0"><label class="check"><input type="checkbox" id="trx-all"> <b>Pilih semua</b></label>${items}</div>
      ${trPathField('trx-path', def)}`,
    yes: 'Ekspor',
    onOpen: () => {
      const all = $('trx-all'), boxes = $$('#dialog-body .trx-item');
      const sync = () => { all.checked = boxes.every((b) => b.checked); };
      sync();
      all.onchange = () => boxes.forEach((b) => { b.checked = all.checked; });
      boxes.forEach((b) => { b.onchange = sync; });
      $('trx-path-browse').onclick = safe(async () => {
        const p = await nativeFileDialog('save', { title: 'Simpan file pemetaan', defaultPath: $('trx-path').value, filters: [{ name: 'Pemetaan (JSON)', extensions: ['json'] }] });
        if (p) $('trx-path').value = p;
      });
    },
  });
  if (!ok) return;
  const ids = $$('#dialog-body .trx-item').filter((b) => b.checked).map((b) => b.value);
  const path = $('trx-path').value.trim();
  if (!ids.length) throw 'Pilih minimal satu pemetaan untuk diekspor.';
  if (!path) throw 'Path file ekspor wajib diisi.';
  const r = await api('transfer_saved_export', { ids, path });
  toast(`${fmt(r.count)} pemetaan diekspor ke ${r.path}.`, 'ok');
}

async function trImportSaved() {
  const ok = await dialog({
    title: 'Impor Pemetaan',
    body: `<p class="hint">Pilih file <code>.json</code> hasil <b>Ekspor…</b>. Pemetaan ditambahkan ke daftar; yang namanya sudah ada diberi akhiran <i>(impor)</i>, tidak ada yang ditimpa.</p>
      ${trPathField('tri-path', '')}`,
    yes: 'Impor',
    onOpen: () => {
      $('tri-path-browse').onclick = safe(async () => {
        const p = await nativeFileDialog('open', { title: 'Pilih file pemetaan', multiple: false, directory: false, filters: [{ name: 'Pemetaan (JSON)', extensions: ['json'] }] });
        if (p) $('tri-path').value = p;
      });
    },
  });
  if (!ok) return;
  const path = $('tri-path').value.trim();
  if (!path) throw 'Pilih file pemetaan yang akan diimpor.';
  const r = await api('transfer_saved_import', { path });
  await trLoadSavedList();
  const notes = [];
  if (r.renamed) notes.push(`${r.renamed} diganti nama karena sudah ada`);
  if (r.skipped) notes.push(`${r.skipped} dilewati (tidak valid)`);
  toast(`${fmt(r.added.length)} pemetaan diimpor: ${r.added.join(', ')}${notes.length ? ' · ' + notes.join(', ') : ''}. Pilih dari daftar untuk memuatnya.`, notes.length ? 'info' : 'ok');
}

$('tr-saved').addEventListener('change', safe(async (e) => {
  const id = e.target.value;
  if (!id) { tr.savedId = null; tr.savedBase = ''; trRenderSavedBar(); return; }
  await trOpenSaved(id);
}));
$('tr-apply-here').onclick = safe(async () => {
  const id = $('tr-saved').value || tr.savedId;
  const x = tr.saved.find((item) => item.id === id);
  if (!x) throw 'Pilih pemetaan tersimpan terlebih dahulu.';
  if (!$('tr-src-table').value || !$('tr-tgt-table').value) throw 'Pilih tabel sumber dan tujuan terlebih dahulu.';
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
const MODE_LABEL = { column: '1 kolom', concat: 'Gabung kolom', constant: 'Nilai tetap', null: 'NULL', expr: 'Ekspresi SQL', lookup: 'Lookup', valuemap: 'Ganti nilai', firstfilled: 'Kolom terisi pertama' };
const TF_LABEL = Object.fromEntries(TRANSFORMS);
const connName = (id) => conns.find((c) => c.id === id)?.name;

/** Ringkasan sumber satu kolom tujuan (HTML aman). */
function mapSource(m) {
  const code = (t) => `<span class="mono">${esc(t)}</span>`;
  const src = (m.sources || []).map(code).join(' + ') || '<span class="muted">—</span>';
  const bits = [];
  switch (m.mode) {
    case 'column': bits.push(`← ${src}`); break;
    case 'concat': bits.push(`← ${src}`, `<span class="hint">pemisah ${code(JSON.stringify(m.separator ?? ''))}</span>`); break;
    case 'constant': bits.push(`= ${code(JSON.stringify(m.constant ?? ''))}`); break;
    case 'null': bits.push('<span class="muted">NULL</span>'); break;
    case 'expr': bits.push(`= ${code(m.expr || '—')}`); break;
    case 'lookup': {
      const steps = (m.lookup || []).map((s) => `${s.side === 'tgt' ? 'DB tujuan' : 'DB asal'} ${code(`${s.table}.${(s.match_cols || []).join('+')}`)} → ${code(s.result_col)}`);
      bits.push(`${src} ⇒ ${steps.join(' ⇒ ') || '—'}`);
      break;
    }
    case 'valuemap': {
      const vm = m.value_map || [];
      const shown = vm.slice(0, 4).map((e) => `${code(e.from === '' ? '(kosong)' : e.from)}→${e.to == null ? 'NULL' : code(e.to)}`).join(', ');
      bits.push(`← ${src}`, `<span class="hint">${fmt(vm.length)} pasangan: ${shown}${vm.length > 4 ? ', …' : ''}</span>`);
      break;
    }
    case 'firstfilled': {
      const vm = m.value_map || [];
      bits.push(`kolom terisi pertama: ${(m.sources || []).map(code).join(' › ')}`);
      if (vm.length) bits.push(`<span class="hint">label: ${vm.map((e) => `${code(e.from)}→${code(e.to)}`).join(', ')}</span>`);
      if ((m.conflict_rules || []).length) bits.push(`<span class="hint">bila bentrok: ${m.conflict_rules.map((r) => `${r.cols.join('+')}→${code(r.pick)}`).join(', ')}</span>`);
      bits.push(`<span class="hint">${m.on_conflict === 'first' ? 'pakai yang pertama' : 'blokir bila bentrok'}</span>`);
      break;
    }
    default: bits.push(`<span class="muted">${esc(m.mode || '—')}</span>`);
  }
  const tags = [];
  if (m.match_mode === 'exact') tags.push('persis');
  if (['lookup', 'valuemap'].includes(m.mode) && m.empty_as_null) tags.push('kosong → NULL');
  if (m.mode === 'lookup' || m.mode === 'valuemap') tags.push({ error: 'blokir bila tak ketemu', null: 'tak ketemu → NULL', keep: 'tak terdaftar dibiarkan' }[m.on_missing || 'error'] || '');
  if (m.on_overflow === 'null') tags.push('terlalu panjang → NULL');
  if (m.on_overflow === 'truncate' || (m.transforms || []).includes('truncate_len')) tags.push('terlalu panjang → potong');
  if (m.if_null != null) tags.push(`bila kosong → ${JSON.stringify(m.if_null)}`);
  if (m.skip_bad) tags.push('lewati baris bermasalah');
  for (const t of (m.transforms || []).filter((x) => x !== 'truncate_len')) tags.push(TF_LABEL[t] || t);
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
      <div class="s">${esc([x.src_table, x.tgt_table].filter(Boolean).join(' → '))} · ${fmt((x.mappings || []).length)} kolom</div>
      <div class="s">${esc(x.updated || '')}</div>
    </div></div>`).join('') : `<div class="empty">${mp.list.length ? 'Tidak ada yang cocok.' : 'Belum ada pemetaan tersimpan. Simpan dari Transfer Kustom.'}</div>`;
}

function renderMapView() {
  const x = mp.list.find((i) => i.id === mp.id);
  const box = $('maps-view');
  if (!x) { box.innerHTML = '<div class="card muted">Pilih pemetaan di sebelah kiri.</div>'; return; }
  const side = (conn, db, table) => {
    const n = connName(conn);
    return `${n ? esc(n) : `<span class="badge warn">koneksi tidak ditemukan</span>`} · <span class="mono">${esc(db || '—')}.${esc(table || '—')}</span>`;
  };
  const rows = (x.mappings || []).map((m) => `<tr>
      <td class="mono">${esc(m.target)}</td>
      <td><span class="badge">${esc(MODE_LABEL[m.mode] || m.mode)}</span></td>
      <td>${mapSource(m)}</td></tr>`).join('');
  box.innerHTML = `<div class="card">
    <div class="mp-head">
      <div><h2>${esc(x.name)}</h2><div class="muted small">Diperbarui ${esc(x.updated || '—')}</div></div>
      <div class="actions tight">
        <button class="btn primary" data-a="open">Buka di Transfer Kustom</button>
        <button class="btn" data-a="rename">Ganti nama</button>
        <button class="btn ghost" data-a="export">Ekspor…</button>
        <button class="btn danger ghost" data-a="delete">Hapus</button>
      </div>
    </div>
    <dl class="mp-meta">
      <dt>Asal</dt><dd>${side(x.src_conn, x.src_db, x.src_table)}${(x.joins || []).map((j) => ` <span class="badge acc">${esc(j.kind || 'LEFT')} JOIN ${esc(j.table)} AS ${esc(j.alias)}</span>`).join('')}</dd>
      <dt>Tujuan</dt><dd>${side(x.tgt_conn, x.tgt_db, x.tgt_table)}</dd>
      <dt>Mode tulis</dt><dd>${esc(x.write_mode || 'INSERT')}${x.truncate_first ? ' · kosongkan tujuan dulu' : ''}${x.atomic === false ? ' · non-atomik' : ' · atomik'} · batch ${fmt(x.batch_size || 1000)}${x.limit ? ` · batas ${fmt(x.limit)} baris` : ''}</dd>
      <dt>Filter baris</dt><dd>${x.where_clause ? `<span class="mono">${esc(x.where_clause)}</span>` : '<span class="muted">tanpa filter</span>'}</dd>
    </dl>
    <h3>${fmt((x.mappings || []).length)} kolom tujuan</h3>
    <div class="table-wrap" style="max-height:480px"><table>
      <thead><tr><th>Kolom tujuan</th><th>Cara mengisi</th><th>Sumber &amp; opsi</th></tr></thead>
      <tbody>${rows || '<tr><td colspan="3" class="muted">Tidak ada kolom.</td></tr>'}</tbody>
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
    title: 'Ganti nama pemetaan',
    body: `<label>Nama baru<input id="mpr-name" value="${esc(x.name)}" maxlength="120"></label>
      <p class="hint">Hanya namanya yang berubah; isi pemetaan tetap.</p>`,
    yes: 'Simpan',
  });
  if (!ok) return;
  const name = $('mpr-name').value.trim();
  if (!name) throw 'Nama pemetaan wajib diisi.';
  if (name === x.name) return;
  const r = await api('transfer_saved_rename', { id: x.id, name });
  await mapsAfterChange();
  toast(`Diganti nama menjadi "${r.name}".`, 'ok');
}

async function mapDelete(x) {
  const ok = await dialog({
    title: 'Hapus pemetaan tersimpan?',
    body: `<p>Pemetaan <b>${esc(x.name)}</b> (${esc(x.src_table)} → ${esc(x.tgt_table)}, ${fmt((x.mappings || []).length)} kolom) dihapus dari daftar. Database tidak terpengaruh. Pemetaan yang sudah diekspor ke file tidak ikut terhapus.</p>`,
    yes: 'Hapus',
    danger: true,
  });
  if (!ok) return;
  await api('transfer_saved_delete', { id: x.id });
  if (mp.id === x.id) mp.id = null;
  await mapsAfterChange();
  toast(`Pemetaan "${x.name}" dihapus.`, 'info');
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
      ? `${act} langkah aktif siap divalidasi. Klik Validasi Semua Langkah sebelum menjalankan.`
      : 'Tambahkan minimal satu pemetaan lalu klik Validasi Semua Langkah.';
  }
}

function plFillAddSelect() {
  const sel = $('pl-add-sel');
  if (!sel) return;
  const prev = sel.value;
  sel.innerHTML = `<option value="">— Pilih pemetaan tersimpan (${tr.saved.length}) —</option>` +
    tr.saved.map((x) => {
      const pair = [x.src_table, x.tgt_table].filter(Boolean).join(' → ');
      return `<option value="${esc(x.id)}">${esc(x.name)}${pair ? ` (${esc(pair)} · ${fmt((x.mappings || []).length)} kol)` : ''}</option>`;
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
      <div class="s">${fmt((x.steps || []).filter((s) => s.enabled).length)}/${fmt((x.steps || []).length)} langkah aktif · ${x.stop_on_error ? 'berhenti bila error' : 'lanjut bila error'}</div>
      <div class="s">${esc(x.updated || '')}</div>
    </div></div>`).join('') : `<div class="empty">${pl.list.length ? 'Tidak ada yang cocok.' : 'Belum ada pipeline.<br>Isi di kanan lalu klik <b>Simpan</b>.'}</div>`;
}

function plRenderSteps(pf = pl.preflight) {
  if (!pl.draft) pl.draft = plNewDraft();
  const byId = Object.fromEntries(tr.saved.map((m) => [m.id, m]));
  const pfSteps = pf?.steps || [];
  const list = $('pl-steps');
  if (!pl.draft.steps.length) {
    list.innerHTML = '<div class="empty" style="border:1px dashed var(--line);border-radius:8px">Belum ada langkah.<br>Pilih pemetaan di atas lalu klik <b>+ Tambah</b> atau <b>＋ Tambah semua</b>.</div>';
    return;
  }
  const stBadge = {
    siap: '<span class="badge ok">SIAP</span>',
    peringatan: '<span class="badge warn">PERINGATAN</span>',
    error: '<span class="badge err">ERROR</span>',
    hilang: '<span class="badge err">HILANG</span>',
    nonaktif: '<span class="badge">NONAKTIF</span>',
    dibatalkan: '<span class="badge warn">DIBATALKAN</span>',
  };
  list.innerHTML = pl.draft.steps.map((s, idx) => {
    const m = byId[s.mapping_id];
    const p = pfSteps[idx];
    const cls = [!s.enabled ? 'disabled' : '', p && !p.can_run ? 'st-err' : p && s.enabled ? 'st-ok' : ''].filter(Boolean).join(' ');
    const pair = m ? `${m.src_db}.${m.src_table} → ${m.tgt_db}.${m.tgt_table}` : 'pemetaan tidak ditemukan';
    const wm = m?.write_mode || 'INSERT';
    return `<div class="pl-step ${cls}" data-pl-i="${idx}">
      <span class="pl-num">${idx + 1}</span>
      <input type="checkbox" data-pl-en="${idx}" ${s.enabled ? 'checked' : ''} title="Aktifkan/nonaktifkan langkah ini">
      <div class="grow">
        <div class="t">
          <span>${esc(m?.name || s.mapping_id)}</span>
          <span class="badge">${esc(wm)}</span>
          ${m?.truncate_first ? '<span class="badge err">TRUNCATE</span>' : ''}
          ${p ? (stBadge[p.status] || '') : (!m ? '<span class="badge err">HILANG</span>' : '')}
        </div>
        <div class="s">${esc(pair)}${m ? ` · ${fmt((m.mappings || []).length)} kolom` : ''}</div>
        ${p?.message ? `<div class="pl-msg ${p.can_run ? 'muted' : 'danger-text'}">${esc(p.message)}</div>` : ''}
      </div>
      <div class="actions tight">
        <button class="btn icon ghost" type="button" data-pl-up="${idx}" ${idx === 0 ? 'disabled' : ''} title="Naikkan urutan">↑</button>
        <button class="btn icon ghost" type="button" data-pl-dn="${idx}" ${idx === pl.draft.steps.length - 1 ? 'disabled' : ''} title="Turunkan urutan">↓</button>
        <button class="btn small ghost" type="button" data-pl-open="${esc(s.mapping_id)}" ${m ? '' : 'disabled'} title="Buka di Transfer Kustom">Buka</button>
        <button class="btn icon danger ghost" type="button" data-pl-rm="${idx}" title="Hapus dari pipeline">✕</button>
      </div>
    </div>`;
  }).join('');
}

function plRenderEditor() {
  if (!pl.draft) pl.draft = plNewDraft();
  const isNew = !pl.draft.id;
  $('pl-form-title').textContent = isNew ? 'Pipeline Baru' : `Edit: ${pl.draft.name}`;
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
  $('pl-form-title').textContent = `Edit: ${saved.name}`;
  $('pl-dup').hidden = $('pl-del').hidden = false;
  toast(`Pipeline "${saved.name}" disimpan (${saved.steps.length} langkah).`, 'ok');
}

function plRenderPreflightResult(r) {
  const cls = r.can_run ? (r.steps.some((s) => s.warnings > 0) ? 'warn' : 'ok') : 'err';
  const rows = r.steps.map((s) => {
    const sc = s.status === 'siap' ? 'ok' : s.status === 'peringatan' || s.status === 'dibatalkan' ? 'warn' : s.status === 'nonaktif' ? '' : 'err';
    const fixBtn = !s.can_run && s.status !== 'hilang'
      ? ` <button class="btn small" type="button" data-pl-open="${esc(s.mapping_id)}">Perbaiki →</button>`
      : '';
    return `<tr>
      <td class="num">${s.index}</td>
      <td><b>${esc(s.mapping_name)}</b><div class="small muted mono">${esc(s.source || '—')} → ${esc(s.target || '—')}</div></td>
      <td><span class="badge ${sc}">${esc(s.status.toUpperCase())}</span></td>
      <td class="num">${s.source_rows != null ? fmt(s.source_rows) : '—'}</td>
      <td class="small">${esc(s.message)}${fixBtn}</td>
    </tr>`;
  }).join('');
  $('pl-result').innerHTML = `
    <div class="card">
      <div class="verdict ${cls}">
        <div class="big">${r.can_run ? `✓ ${r.ready_steps} langkah siap dijalankan` : `✕ ${r.failed_steps} langkah bermasalah`}</div>
        <div class="detail">${fmt(r.total_source_rows)} total baris sumber${r.disabled_steps ? ` · ${r.disabled_steps} nonaktif` : ''}${r.total_excluded ? ` · ${fmt(r.total_excluded)} baris dilewati (opsi lewati)` : ''}</div>
      </div>
      <div class="table-wrap" style="max-height:380px"><table>
        <thead><tr><th>#</th><th>Langkah &amp; Tabel</th><th>Status</th><th>Baris Sumber</th><th>Keterangan</th></tr></thead>
        <tbody>${rows}</tbody>
      </table></div>
    </div>`;
}

function renderPipelineReport(r, target) {
  const vc = r.verdict === 'SELESAI' ? 'ok' : r.verdict === 'SEBAGIAN_GAGAL' || r.verdict === 'DIBATALKAN' ? 'warn' : 'err';
  const rows = (r.steps || []).map((s) => `<tr>
    <td class="num">${s.index}</td>
    <td><b>${esc(s.mapping_name)}</b><div class="small muted mono">${esc(s.source || '—')} → ${esc(s.target || '—')}</div></td>
    <td><span class="badge ${s.verdict === 'NONAKTIF' ? '' : verdictClass(s.verdict)}">${esc(verdictLabel[s.verdict] || s.verdict)}</span></td>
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
        <div class="stat"><div class="k">Berhasil</div><div class="v">${fmt(r.succeeded)} / ${fmt(r.active_steps)}</div></div>
        <div class="stat ${r.failed ? 'warn' : ''}"><div class="k">Gagal</div><div class="v">${fmt(r.failed)}</div></div>
        <div class="stat"><div class="k">Dilewati</div><div class="v">${fmt(r.skipped)}</div></div>
        <div class="stat"><div class="k">Total ditulis</div><div class="v">${fmt(r.total_rows_written)}</div></div>
        <div class="stat"><div class="k">Durasi</div><div class="v">${dur(r.duration_ms)}</div></div>
      </div>
      <div class="table-wrap" style="max-height:420px"><table>
        <thead><tr><th>#</th><th>Langkah &amp; Tabel</th><th>Hasil</th><th>Ditulis</th><th>Durasi</th><th>Keterangan</th></tr></thead>
        <tbody>${rows}</tbody>
      </table></div>
      <p class="hint" style="margin-top:10px">Laporan gabungan: <span class="mono">${esc(r.report_path || '-')}</span></p>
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
  if (!id) return fail('Pilih pemetaan tersimpan terlebih dahulu.');
  if (!pl.draft) pl.draft = plNewDraft();
  pl.draft.steps.push({ mapping_id: id, enabled: true });
  plInvalidatePreflight();
  plRenderSteps();
};
$('pl-add-all').onclick = () => {
  if (!tr.saved.length) return fail('Belum ada pemetaan tersimpan.');
  if (!pl.draft) pl.draft = plNewDraft();
  const have = new Set(pl.draft.steps.map((s) => s.mapping_id));
  let added = 0;
  for (const m of tr.saved) {
    if (!have.has(m.id)) { pl.draft.steps.push({ mapping_id: m.id, enabled: true }); added++; }
  }
  if (!added) return toast('Semua pemetaan tersimpan sudah ada di pipeline ini.');
  plInvalidatePreflight();
  plRenderSteps();
  toast(`${added} pemetaan ditambahkan ke pipeline.`, 'ok');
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
  pl.draft.name = ($('pl-name').value.trim() || 'Pipeline') + ' (salinan)';
  plRenderList();
  plRenderEditor();
  toast('Salinan pipeline dibuat. Klik Simpan untuk menyimpannya.');
};
$('pl-del').onclick = () => busy($('pl-del'), async () => {
  if (!pl.draft?.id) return;
  const name = pl.draft.name;
  const ok = await dialog({
    title: 'Hapus pipeline?',
    body: `<p>Pipeline <b>${esc(name)}</b> dihapus dari daftar. Pemetaan tersimpan &amp; database tidak terpengaruh.</p>`,
    yes: 'Hapus',
    danger: true,
  });
  if (!ok) return;
  await api('pipeline_delete', { id: pl.draft.id });
  pl.id = null;
  pl.draft = plNewDraft();
  $('pl-result').innerHTML = '';
  await loadPipelines();
  toast(`Pipeline "${name}" dihapus.`, 'info');
});
$('pl-preflight').onclick = (e) => busy(e.currentTarget, async () => {
  if (!pl.draft?.steps.length) throw 'Tambahkan minimal satu pemetaan.';
  if (!pl.draft.steps.some((s) => s.enabled)) throw 'Aktifkan minimal satu langkah.';
  showProgress('Validasi pipeline…', 'Memeriksa seluruh langkah aktif…');
  let r;
  try { r = await api('preflight_pipeline', { req: { steps: pl.draft.steps, deep: true } }); }
  finally { hideProgress(); }
  plRenderSteps(r);
  plRenderPreflightResult(r);
  if (r.can_run) {
    pl.preflight = r;
    pl.preflightSnap = plSnapDraft();
    $('pl-run').disabled = false;
    $('pl-run-hint').textContent = `Semua ${r.ready_steps} langkah aktif lolos validasi (${fmt(r.total_source_rows)} baris). Siap dijalankan.`;
  } else {
    plInvalidatePreflight();
    $('pl-run-hint').textContent = `${r.failed_steps} langkah bermasalah — perbaiki pemetaannya lalu validasi ulang.`;
  }
  $('pl-result').scrollIntoView({ behavior: 'smooth', block: 'start' });
});
$('pl-run').onclick = async () => {
  if (!pl.preflight || pl.preflightSnap !== plSnapDraft()) {
    plInvalidatePreflight();
    return fail('Urutan/opsi pipeline berubah sejak validasi — validasi ulang dulu.');
  }
  const pf = pl.preflight;
  const name = $('pl-name').value.trim() || pl.draft?.name || 'Batch Pipeline';
  const stopErr = $('pl-stop-err').checked;
  const ackParts = [];
  if (pf.has_truncate) ackParts.push('tabel tujuan pada langkah bertanda TRUNCATE akan dikosongkan');
  if (pf.total_excluded) ackParts.push(`${fmt(pf.total_excluded)} baris bermasalah akan dilewati`);
  const ok = await dialog({
    title: `Jalankan pipeline "${name}"?`,
    body: `<ul>
      <li><b>${fmt(pf.active_steps)}</b> langkah aktif · total <b>${fmt(pf.total_source_rows)}</b> baris sumber</li>
      <li>Penanganan error: <b>${stopErr ? 'Berhenti di error pertama' : 'Catat error &amp; lanjut langkah berikutnya'}</b></li>
      ${pf.has_truncate ? '<li class="danger-text"><b>Ada langkah dengan opsi Kosongkan tabel tujuan (TRUNCATE).</b></li>' : ''}
      ${pf.total_excluded ? `<li class="danger-text"><b>Total ${fmt(pf.total_excluded)} baris dilewati</b> karena opsi lewati baris bermasalah.</li>` : ''}
    </ul>`,
    ack: ackParts.length ? `Saya paham ${ackParts.join(' dan ')}` : null,
    yes: 'Jalankan Pipeline',
    danger: pf.has_truncate,
  });
  if (!ok) return;
  showProgress('Menjalankan Batch Pipeline…', `${pf.active_steps} langkah…`);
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
    toast(r.ok ? `Pipeline "${r.pipeline_name}" selesai.` : `Pipeline selesai: ${r.verdict}.`, r.ok ? 'ok' : 'err');
  } catch (e) { fail(e); }
  finally { hideProgress(); }
};

let lastPreflight = null;
function invalidatePreflight() {
  lastPreflight = null;
  $('tr-run').disabled = true;
  if ($('tr-st-run')) $('tr-st-run').disabled = true;
  $('tr-run-hint').textContent = 'Jalankan Validasi Penuh dulu. Tombol transfer aktif bila tidak ada error.';
  trRenderSticky();
}

async function preflight(deep, btn) {
  await busy(btn, async () => {
    const spec = buildSpec();
    if (!spec.mappings.length) throw 'Belum ada kolom yang dipetakan.';
    vmCheck();
    if (deep) showProgress('Validasi penuh…', 'Menganalisis seluruh data sumber (NULL, panjang, tanggal 0000, angka)…');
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
          <div class="big">${ne ? `✕ ${ne} error — transfer diblokir` : deep ? '✓ Lolos validasi' : 'Pratinjau (isi data belum dianalisis)'}</div>
          <div class="detail">${r.source_rows != null ? fmt(r.source_rows) + ' baris akan ditransfer · ' : ''}tujuan saat ini ${fmt(r.target_rows)} baris · engine ${esc(r.src_engine)} → ${esc(r.tgt_engine)}</div>
        </div>
        ${issuesView(r.issues, { onFix: (i, id) => safe(() => trApplyFix(i, id))(), onGoto: trGoto })}
        ${r.rows_excluded ? `<div class="callout warn">↷ <b>${fmt(r.rows_excluded)} baris akan dilewati</b> karena bermasalah dan tidak dimigrasikan. Database asal tidak berubah. <button class="btn small ghost" type="button" id="tr-skip-csv">Simpan daftar (CSV)…</button></div>` : ''}
        ${ffConflictsView(r)}
        <h3>Contoh hasil (10 baris pertama)</h3>
        <div class="table-wrap" style="max-height:300px"><table>
          <thead><tr>${r.sample_columns.map((c) => `<th>${esc(c)}</th>`).join('')}</tr></thead>
          <tbody>${r.sample_rows.map((row) => `<tr>${row.map((v) => v == null ? '<td class="null">NULL</td>' : `<td class="mono">${esc(v.length > 120 ? v.slice(0, 120) + '…' : v)}</td>`).join('')}</tr>`).join('') || `<tr><td colspan="${r.sample_columns.length}" class="muted">Tidak ada baris yang cocok dengan filter.</td></tr>`}</tbody>
        </table></div>
        <h3>SQL baca sumber</h3><div class="pre-wrap"><pre>${esc(r.select_sql)}</pre></div>
      </div>`;
    ffBindConflicts(r);
    if ($('tr-skip-csv')) $('tr-skip-csv').onclick = safe(() => trExportSkipped(buildSpec()));
    if (deep && r.can_run) {
      lastPreflight = { spec: JSON.stringify(spec), rows: r.source_rows, target: r.target_rows, excluded: r.rows_excluded || 0 };
      $('tr-run').disabled = false;
      $('tr-run-hint').textContent = `Validasi lolos (${fmt(r.source_rows)} baris). Transfer siap dijalankan.`;
      trRenderSticky(`<span class="badge ok">✓ Lolos validasi (${fmt(r.source_rows)} baris)</span>${nw ? ` <span class="badge warn">${nw} peringatan</span>` : ''}`);
    } else {
      invalidatePreflight();
      if (deep) {
        $('tr-run-hint').textContent = 'Perbaiki error di atas lalu validasi ulang.';
        trRenderSticky(`<span class="badge err">✕ ${ne} error</span>${nw ? ` <span class="badge warn">${nw} peringatan</span>` : ''} · klik item di panel hasil untuk langsung melompat`);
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
  if (!lastPreflight || lastPreflight.spec !== JSON.stringify(spec)) { invalidatePreflight(); return fail('Pengaturan berubah sejak validasi — validasi ulang dulu.'); }
  const modeText = { INSERT: 'INSERT (gagal bila duplikat)', INSERT_IGNORE: 'INSERT IGNORE (duplikat dilewati)', UPSERT: 'UPSERT (perbarui bila kunci sama)' }[spec.write_mode];
  const ok = await dialog({
    title: 'Jalankan transfer?',
    body: `<ul>
      <li><span class="mono">${esc(spec.src_db)}.${esc(spec.src_table)}</span> → <span class="mono">${esc(spec.tgt_db)}.${esc(spec.tgt_table)}</span></li>
      <li>${fmt(lastPreflight.rows)} baris · ${spec.mappings.length} kolom · ${modeText}</li>
      <li>${spec.atomic ? 'Atomik: bila gagal, semua perubahan di-ROLLBACK.' : '<b>Non-atomik:</b> batch yang sudah masuk tetap tersimpan bila gagal di tengah.'}</li>
      ${spec.truncate_first ? `<li class="danger-text"><b>${fmt(lastPreflight.target)} baris yang ada di tabel tujuan akan DIHAPUS lebih dulu.</b></li>` : ''}
      ${lastPreflight.excluded ? `<li class="danger-text"><b>${fmt(lastPreflight.excluded)} baris dilewati</b> karena bermasalah (tidak dimigrasikan; database asal tidak berubah).</li>` : ''}
    </ul>`,
    ack: [spec.truncate_first ? `isi ${spec.tgt_table} akan dihapus` : '', lastPreflight.excluded ? `${fmt(lastPreflight.excluded)} baris tidak dimigrasikan` : '']
      .filter(Boolean).join(' dan ').replace(/^./, (c) => `Saya paham ${c}`) || null,
    yes: 'Jalankan', danger: spec.truncate_first,
  });
  if (!ok) return;
  spec.confirm_overwrite = spec.truncate_first;
  spec.confirm_skip = lastPreflight.excluded > 0;
  tr.lastRunSpec = spec;
  showProgress('Transfer data…');
  try {
    const r = await api('run_transfer', { spec });
    renderTransferReport(r, $('tr-result'), { csvSpec: r.rows_excluded ? spec : null });
    invalidatePreflight();
    toast(r.error ? 'Transfer tidak selesai — lihat detail.' : `Transfer selesai: ${verdictLabel[r.verdict] || r.verdict}.`, r.error || verdictClass(r.verdict) === 'err' ? 'err' : 'ok');
  } catch (e) { fail(e); }
  finally { hideProgress(); }
};

function renderTransferReport(r, target, { csvSpec = null } = {}) {
  const cls = r.error ? (r.verdict === 'DIBATALKAN' ? 'warn' : 'err') : verdictClass(r.verdict);
  target.innerHTML = `
    <div class="card">
      <div class="verdict ${cls}">
        <div class="big">${esc(verdictLabel[r.verdict] || r.verdict)}</div>
        <div class="detail">${esc(r.error || r.verdict_detail)}</div>
      </div>
      <div class="stats">
        <div class="stat"><div class="k">Baris sumber</div><div class="v">${fmt(r.rows_source)}</div></div>
        <div class="stat"><div class="k">Dibaca</div><div class="v">${fmt(r.rows_read)}</div></div>
        <div class="stat"><div class="k">Ditulis</div><div class="v">${fmt(r.rows_written)}</div></div>
        <div class="stat"><div class="k">Dilewati</div><div class="v">${fmt(r.rows_skipped)}</div></div>
        ${r.rows_excluded ? `<div class="stat warn"><div class="k">Dilewati (bermasalah)</div><div class="v">${fmt(r.rows_excluded)}</div></div>` : ''}
        <div class="stat"><div class="k">Tujuan sebelum → sesudah</div><div class="v">${fmt(r.target_before)} → ${fmt(r.target_after)}</div></div>
        <div class="stat"><div class="k">Durasi</div><div class="v">${dur(r.duration_ms)}</div></div>
      </div>
      ${r.rolled_back ? '<div class="callout warn">↩ <b>ROLLBACK</b> — tabel tujuan dikembalikan ke kondisi sebelum transfer. Tidak ada data yang berubah.</div>' : ''}
      ${r.columns?.length ? `<h3>Verifikasi checksum per kolom ${r.row_checksum_match != null ? `· checksum per baris <span class="badge ${r.row_checksum_match ? 'ok' : 'err'}">${r.row_checksum_match ? 'COCOK' : 'BEDA'}</span>` : ''} <a class="small" data-goto-help="verifikasi">apa artinya?</a></h3>
      <div class="table-wrap" style="max-height:320px"><table>
        <thead><tr><th>Kolom</th><th>Checksum sumber</th><th>Checksum tujuan</th><th>Hasil</th></tr></thead>
        <tbody>${r.columns.map((c) => `<tr><td class="mono">${esc(c.column)}</td><td class="mono">${esc(c.source)}</td><td class="mono">${esc(c.target)}</td>
          <td><span class="badge ${c.match ? 'ok' : c.type_converted ? 'warn' : 'err'}">${c.match ? 'COCOK' : c.type_converted ? 'KONVERSI TIPE' : 'BEDA'}</span></td></tr>`).join('')}</tbody>
      </table></div>` : ''}
      ${r.rows_excluded && csvSpec ? `<div class="callout warn">↷ ${fmt(r.rows_excluded)} baris tidak dimigrasikan karena bermasalah. <button class="btn small ghost" type="button" data-skip-csv>Simpan daftar (CSV)…</button></div>` : ''}
      ${r.issues?.length ? `<h3>Temuan validasi</h3>${issuesView(r.issues)}` : ''}
      <p class="hint" style="margin-top:10px">Laporan: <span class="mono">${esc(r.report_path || '-')}</span></p>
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
    toast('Dialog file tidak tersedia — ketik path file secara manual.', 'err');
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
  dumpState.autoPath = `${dumpState.dir.replace(/\/$/, '')}/${db.replace(/[^\w.-]/g, '_')}_${dumpStamp()}${dumpExt()}`;
  $('dump-ex-path').value = dumpState.autoPath;
}

$('dump-ex-conn').addEventListener('change', safe(async () => { await fillDbSelect($('dump-ex-conn'), $('dump-ex-db')); await dumpExDbChanged(); }));
$('dump-ex-db').addEventListener('change', safe(dumpExDbChanged));
async function dumpExDbChanged({ selected = [] } = {}) {
  const el = $('dump-ex-tables');
  if (!$('dump-ex-db').value) { el.innerHTML = '<div class="muted small pad">Pilih database dulu.</div>'; return; }
  el.innerHTML = '<div class="muted small pad">Memuat tabel…</div>';
  const base = (await getTables($('dump-ex-conn').value, $('dump-ex-db').value)).filter((t) => t.table_type === 'BASE TABLE');
  checklist(el, base.map((t) => ({ value: t.name, label: t.name, hint: `${t.engine} · ~${fmt(t.rows_estimate)} · ${bytes(t.size_bytes)}` })), { placeholder: 'Cari tabel…', selected });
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
    title: 'Simpan export database',
    defaultPath: cur || `${db}_${dumpStamp()}${dumpExt()}`,
    filters: [{ name: 'File SQL', extensions: ['sql', 'gz'] }],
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
    verify: $('dump-ex-verify').checked, drop_tables: $('dump-ex-drop').checked, overwrite: false,
  };
  if (!spec.conn || !spec.db) return fail('Pilih koneksi & database sumber.');
  if (!spec.path) return fail('Isi lokasi file export (klik Pilih…).');
  if (!spec.structure && !spec.data && !spec.objects) return fail('Pilih minimal satu isi file: struktur, data, atau objek program.');
  for (;;) {
    showProgress('Export database…');
    try {
      const r = await api('export_db', { spec });
      renderDump(r, $('dump-ex-result'));
      toast(r.ok ? 'Export selesai.' : 'Export selesai dengan masalah — lihat hasil.', r.ok ? 'ok' : 'err');
      return;
    } catch (e) {
      hideProgress();
      if (!String(e).startsWith('FILE_EXISTS')) throw e;
      const ok = await dialog({
        title: 'Timpa file yang sudah ada?',
        body: `<p>File <span class="mono">${esc(spec.path)}</span> sudah ada. Isinya akan diganti setelah export berhasil.</p>`,
        yes: 'Timpa', danger: true,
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
    title: 'Pilih file SQL', multiple: false, directory: false,
    filters: [{ name: 'File SQL', extensions: ['sql', 'gz'] }],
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
  if (!spec.path) throw 'Pilih file SQL dulu.';
  if (!spec.conn) throw 'Pilih koneksi tujuan.';
  if (!spec.db) throw 'Isi nama database tujuan.';
  return spec;
}

async function dumpPreview(spec) {
  $('dump-im-plan').innerHTML = '<div class="card muted">Membaca file…</div>';
  try {
    const p = await api('import_preview', { spec });
    renderImportPlan(p, spec);
    return p;
  } catch (e) { $('dump-im-plan').innerHTML = ''; throw e; }
}

function renderImportPlan(p, spec) {
  const h = p.header;
  const stmts = (list) => `<div class="table-wrap" style="max-height:220px"><table>
    <thead><tr><th>Baris</th><th>Statement</th><th>Keterangan</th></tr></thead>
    <tbody>${list.map((s) => `<tr><td class="num">${fmt(s.line)}</td><td class="mono small" style="white-space:pre-wrap">${esc(s.sql)}</td><td class="small">${esc(s.message)}</td></tr>`).join('')}</tbody>
  </table></div>`;
  $('dump-im-plan').innerHTML = `
    <div class="card">
      <h3 style="margin-top:0">Pratinjau file</h3>
      <div class="stats">
        <div class="stat"><div class="k">Ukuran</div><div class="v">${bytes(p.bytes)}</div><div class="small muted">${p.compressed ? 'gzip' : 'teks'}</div></div>
        <div class="stat"><div class="k">Statement</div><div class="v">${fmt(p.statements)}</div></div>
        <div class="stat"><div class="k">CREATE TABLE</div><div class="v">${fmt(p.creates)}</div></div>
        <div class="stat"><div class="k">Statement data</div><div class="v">${fmt(p.inserts)}</div></div>
        <div class="stat"><div class="k">Verifikasi</div><div class="v">${p.verify_tables ? fmt(p.verify_tables) + ' tabel' : '—'}</div><div class="small muted">${p.verify_tables ? 'checksum tersedia' : 'tidak ada checksum'}</div></div>
      </div>
      ${h ? `<p class="small">Export TautDB dari database <span class="mono">${esc(h.db)}</span> · server ${esc(h.server)} · ${esc(h.created)}</p>`
    : '<p class="small muted">File dari alat lain: data tetap dimuat dengan strict mode, tetapi tidak bisa diverifikasi checksum.</p>'}
      <ul class="small">
        <li>Tujuan <span class="mono">${esc(spec.db)}</span>: ${p.target_exists ? (p.target_tables ? `<b class="danger-text">sudah ada, berisi ${fmt(p.target_tables)} tabel</b>` : 'sudah ada, kosong') : spec.create_db ? 'belum ada — akan dibuat' : '<b class="danger-text">belum ada</b> (centang "buat database")'}</li>
        ${p.conflicts.length ? `<li class="danger-text">${fmt(p.conflicts.length)} tabel di file sudah ada di tujuan: <span class="mono">${esc(p.conflicts.slice(0, 15).join(', '))}${p.conflicts.length > 15 ? ', …' : ''}</span> — CREATE TABLE akan gagal kecuali file memuat DROP TABLE.</li>` : ''}
      </ul>
      ${p.destructive_count ? `<h3><span class="badge err">BERISIKO</span> ${fmt(p.destructive_count)} statement butuh konfirmasi</h3>${stmts(p.destructive)}` : ''}
      ${p.skipped_count ? `<h3><span class="badge info">DILEWATI</span> ${fmt(p.skipped_count)} statement</h3>${stmts(p.skipped)}` : ''}
    </div>`;
}

$('dump-im-preview').onclick = (e) => busy(e.currentTarget, async () => { await dumpPreview(dumpImSpec()); });

$('dump-im-run').onclick = (e) => busy(e.currentTarget, async () => {
  const spec = dumpImSpec();
  const p = await dumpPreview(spec);
  if (!p.target_exists && !spec.create_db) throw `Database ${spec.db} belum ada. Centang "Buat database bila belum ada".`;
  const tgt = conns.find((c) => c.id === spec.conn);
  const risky = p.destructive_count > 0, notEmpty = p.target_tables > 0;
  const ok = await dialog({
    title: 'Mulai import?',
    body: `<ul>
      <li>File <span class="mono">${esc(spec.path)}</span> (${bytes(p.bytes)}, ${fmt(p.statements)} statement)</li>
      <li>Ke <b>${esc(tgt?.name || spec.conn)}</b> · <span class="mono">${esc(spec.db)}</span>${p.target_exists ? '' : ' (dibuat baru)'}</li>
      <li>${spec.stop_on_error ? 'Berhenti di error pertama' : 'Lanjut meski ada error (semua dicatat)'}${p.verify_tables ? ` · ${fmt(p.verify_tables)} tabel diverifikasi checksum` : ''}</li>
      ${risky ? `<li class="danger-text"><b>${fmt(p.destructive_count)} statement berisiko</b> (DROP/TRUNCATE/…) akan dijalankan.</li>` : ''}
      <li class="${notEmpty ? 'danger-text' : ''}">Import tidak atomik: statement yang sudah berjalan tidak dibatalkan bila gagal di tengah.</li>
    </ul>`,
    ack: risky ? `Saya paham ${p.destructive_count} statement berisiko akan dijalankan di ${spec.db}.`
      : notEmpty ? `Saya paham ${spec.db} sudah berisi ${p.target_tables} tabel.` : null,
    yes: 'Mulai Import', danger: risky || notEmpty,
  });
  if (!ok) return;
  spec.confirm_destructive = risky;
  showProgress('Import database…');
  try {
    const r = await api('import_db', { spec });
    renderDump(r, $('dump-im-result'));
    delete cache.dbs[spec.conn];
    dropTableCache(spec.conn, spec.db);
    toast(r.ok ? 'Import selesai.' : 'Import selesai dengan masalah — lihat hasil.', r.ok ? 'ok' : 'err');
  } finally { hideProgress(); }
});

function renderDump(r, target) {
  const st = (s) => s === 'ok' ? 'ok' : s === 'dilewati' ? 'info' : s === 'peringatan' ? 'warn' : 'err';
  const isExport = r.kind === 'export';
  const title = isExport ? (r.ok ? '✓ Export selesai' : 'Export selesai dengan masalah')
    : r.ok ? '✓ Import selesai' + (r.verified ? ' & terverifikasi' : '') : 'Import selesai dengan masalah';
  const tables = isExport
    ? `<thead><tr><th>Tabel</th><th>Status</th><th>Baris</th><th>Keterangan</th></tr></thead>
       <tbody>${r.tables.map((t) => `<tr><td class="mono">${esc(t.table)}</td><td><span class="badge ${st(t.status)}">${esc(t.status.toUpperCase())}</span></td>
         <td class="num">${fmt(t.rows)}</td><td class="small">${esc(t.message)}</td></tr>`).join('')}</tbody>`
    : `<thead><tr><th>Tabel</th><th>Verifikasi</th><th>Baris</th><th>Keterangan</th></tr></thead>
       <tbody>${r.tables.map((t) => `<tr><td class="mono">${esc(t.table)}</td>
         <td><span class="badge ${verdictClass(t.verdict)}">${esc(verdictLabel[t.verdict] || t.verdict)}</span></td>
         <td class="num">${fmt(t.rows)}</td><td class="small">${esc(t.message)}</td></tr>`).join('')}</tbody>`;
  target.innerHTML = `
    <div class="card">
      <div class="verdict ${r.ok ? 'ok' : 'err'}">
        <div class="big">${title}</div>
        <div class="detail">${esc(r.summary)} · ${dur(r.duration_ms)}</div>
      </div>
      <p class="small">${isExport ? 'File' : 'Dari file'}: <span class="mono">${esc(r.path)}</span>${r.bytes ? ` · ${bytes(r.bytes)}${r.compressed ? ' (gzip)' : ''}` : ''}
        · ${isExport ? 'database' : 'ke'} <span class="mono">${esc(r.db)}</span> (${esc(r.conn)})</p>
      ${r.issues.length ? issuesView(r.issues) : ''}
      ${r.errors?.length ? `<h3>Statement gagal (${fmt(r.failed)})</h3>
      <div class="table-wrap" style="max-height:320px"><table>
        <thead><tr><th>Baris</th><th>Statement</th><th>Error</th></tr></thead>
        <tbody>${r.errors.map((x) => `<tr><td class="num">${fmt(x.line)}</td><td class="mono small" style="white-space:pre-wrap">${esc(x.sql)}</td><td class="small">${esc(x.message)}</td></tr>`).join('')}</tbody>
      </table></div>` : ''}
      ${r.tables.length ? `<h3>${isExport ? 'Tabel' : 'Verifikasi tabel'}</h3><div class="table-wrap"><table>${tables}</table></div>` : ''}
      ${r.objects?.length ? `<h3>View, routine, trigger &amp; event</h3>
      <div class="table-wrap"><table>
        <thead><tr><th>Jenis</th><th>Nama</th><th>Status</th><th>Keterangan</th></tr></thead>
        <tbody>${r.objects.map((t) => `<tr><td><span class="badge">${esc(t.verdict)}</span></td><td class="mono">${esc(t.table)}</td>
          <td><span class="badge ${st(t.status)}">${esc(t.status.toUpperCase())}</span></td><td class="small">${esc(t.message)}</td></tr>`).join('')}</tbody>
      </table></div>` : ''}
      <p class="hint" style="margin-top:10px">Laporan: <span class="mono">${esc(r.report_path || '-')}</span></p>
    </div>`;
}

/* ------------------------------------------------------------- Laporan */
const reportKind = (f) => {
  const k = f.startsWith('transfer_') ? ['TRANSFER', 'acc'] : f.startsWith('pipeline_') ? ['PIPELINE', 'acc']
    : f.startsWith('clone_') ? ['CLONE', 'ok'] : f.startsWith('merge_') ? ['GABUNG', 'ok']
    : f.startsWith('audit_') ? ['AUDIT', 'info'] : f.startsWith('export_') ? ['EXPORT', 'info']
    : f.startsWith('import_') ? ['IMPORT', 'acc'] : ['', ''];
  return `<span class="badge ${k[1]}">${k[0]}</span>`;
};
const reportName = (f) => f.replace(/^(transfer|pipeline|clone|merge|audit|export|import)_/, '').replace(/\.json$/, '');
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
    </div></div>`).join('') : '<div class="empty">Belum ada laporan.</div>';
  $$('.item', $('reports-list')).forEach((el) => el.onclick = () => openReport(el.dataset.f).catch(fail));
}
$('reports-filter').addEventListener('input', renderReportList);
$('reports-refresh').onclick = (e) => busy(e.currentTarget, loadReports);

async function openReport(file) {
  $$('.item', $('reports-list')).forEach((x) => x.classList.toggle('active', x.dataset.f === file));
  const r = await api('read_report', { file });
  const view = $('report-view');
  if (r.kind === 'transfer') renderTransferReport(r, view);
  else if (r.kind === 'pipeline') renderPipelineReport(r, view);
  else if (r.kind === 'clone' || r.kind === 'merge') renderClone(r, view);
  else if (r.kind === 'audit') renderAudit(r, view);
  else if (r.kind === 'export' || r.kind === 'import') renderDump(r, view);
  else view.innerHTML = `<div class="card"><pre>${esc(JSON.stringify(r, null, 2))}</pre></div>`;
}

/* =====================================================================
   DB Designer
   ===================================================================== */
const ds = {
  conn: '', db: '', table: null, meta: null, design: null, base: null, tab: 'cols',
  dataOffset: 0, dataSortCol: '', dataSortDir: '', dataFilterCol: '', dataFilterOp: 'contains', dataFilterVal: '',
  refCols: {}, metaCache: {}, kind: 'TABLE', obj: null, dbOpen: true,
};
const NUMERIC = ['TINYINT', 'SMALLINT', 'MEDIUMINT', 'INT', 'INTEGER', 'BIGINT', 'DECIMAL', 'NUMERIC', 'FLOAT', 'DOUBLE', 'REAL'];
const DATETIME = ['TIMESTAMP', 'DATETIME'];
const TYPE_GROUPS = [
  ['Angka', ['INT', 'BIGINT', 'TINYINT', 'SMALLINT', 'MEDIUMINT', 'DECIMAL', 'FLOAT', 'DOUBLE', 'BIT', 'BOOLEAN']],
  ['Teks', ['VARCHAR', 'CHAR', 'TEXT', 'TINYTEXT', 'MEDIUMTEXT', 'LONGTEXT', 'ENUM', 'SET', 'JSON', 'UUID']],
  ['Tanggal & waktu', ['DATE', 'DATETIME', 'TIMESTAMP', 'TIME', 'YEAR']],
  ['Biner', ['BLOB', 'TINYBLOB', 'MEDIUMBLOB', 'LONGBLOB', 'BINARY', 'VARBINARY']],
  ['Lainnya', ['INTEGER', 'NUMERIC', 'REAL', 'BOOL', 'SERIAL', 'INET4', 'INET6', 'GEOMETRY', 'POINT', 'LINESTRING', 'POLYGON', 'MULTIPOINT', 'MULTILINESTRING', 'MULTIPOLYGON', 'GEOMETRYCOLLECTION']],
];
const LEN_DEFAULT = { VARCHAR: '255', CHAR: '10', VARBINARY: '255', BINARY: '16', DECIMAL: '12,2', NUMERIC: '12,2', ENUM: "'a','b'", SET: "'a','b'" };
const LEN_HINT = { VARCHAR: '255', CHAR: '10', DECIMAL: '12,2', ENUM: "'a','b'", SET: "'a','b'", DATETIME: '0–6', TIMESTAMP: '0–6', TIME: '0–6' };

const newCol = (o = {}) => ({ name: '', original: null, data_type: 'VARCHAR', length: '255', unsigned: false, zerofill: false, nullable: true, default_kind: 'null', default_value: '', auto_increment: false, on_update: '', collation: '', comment: '', generated: '', ...o });
const isDirty = () => ds.obj ? (!ds.obj.ro && ds.obj.sql !== ds.obj.base) : (!!ds.design && (ds.base === null || JSON.stringify(ds.design) !== ds.base));

async function dsConfirmDiscard() {
  if (!isDirty()) return true;
  return dialog({ title: 'Buang perubahan?', body: `<p>Perubahan pada <b>${esc(ds.obj ? (ds.obj.original || 'objek baru') : ds.design.name)}</b> belum disimpan.</p>`, yes: 'Buang perubahan', no: 'Tetap di sini', danger: true });
}

async function dsEnter() {
  const sel = $('ds-conn');
  if (!sel.value && conns.length === 1) { sel.value = conns[0].id; syncCombo(sel); }
  if (sel.value && sel.value !== ds.conn) await dsConnChanged();
  else if (!sel.value) $('ds-dbs').innerHTML = `<div class="empty">${conns.length ? 'Pilih koneksi di atas.' : 'Belum ada koneksi. <a data-view-link="conn">Tambah →</a>'}</div>`;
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
    toast(`Database ${ds.db} sudah tidak ada di server.`, 'err');
    await dsConnChanged();
    return;
  }
  await dsSelectDb(ds.db, true);   // database sama: editor yang terbuka tidak ditutup
});
$('ds-refresh').onclick = (e) => busy(e.currentTarget, () => refreshConn(ds.conn));
$('ds-refresh-db').onclick = (e) => busy(e.currentTarget, () => refreshConn(ds.conn, { dbName: ds.db }));

async function dsConnChanged() {
  ds.conn = $('ds-conn').value;
  ds.db = ''; ds.table = null; ds.design = null; ds.roTable = null; ds.base = null; ds.refCols = {}; ds.obj = null;
  ds.dataSortCol = ''; ds.dataSortDir = ''; ds.dataFilterCol = ''; ds.dataFilterOp = 'contains'; ds.dataFilterVal = '';
  $('ds-tables').innerHTML = ''; $('ds-tables-head').hidden = true;
  const c = connById(ds.conn);
  const mysql = !c || isMysqlFamily(c);
  const eng = connEngine(c);
  ds.tab = mysql ? 'cols' : 'data';
  if ($('ds-ns-title')) $('ds-ns-title').textContent = eng === 'postgres' ? 'Schema' : 'Database';
  $('ds-new-db').hidden = !mysql;
  $$('#ds-kind [data-kind="FUNCTION"], #ds-kind [data-kind="PROCEDURE"]').forEach((b) => { b.hidden = !mysql; });
  if (!mysql && (ds.kind === 'FUNCTION' || ds.kind === 'PROCEDURE')) ds.kind = 'TABLE';
  dsDbPane(false);
  dsEmptyEditor();
  renderEnvIndicators();
  if (!ds.conn) return;
  $('ds-dbs').innerHTML = '<div class="empty">Memuat…</div>';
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
  const mysql = isMysqlFamily(connById(ds.conn));
  $('ds-dbs').innerHTML = dbs.length ? dbs.map((d) => `
    <div class="item ${d === ds.db ? 'active' : ''}" data-db="${esc(d)}">
      <span>🗄</span><div class="grow"><div class="t">${esc(d)}</div></div>
      ${mysql ? `<button class="btn icon ghost act" data-drop-db="${esc(d)}" title="Hapus database">🗑</button>` : ''}
    </div>`).join('') : '<div class="empty">Tidak ada database.</div>';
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
    dsEmptyEditor();
  }
  ds.db = dbName;
  ds.refCols = {};
  dsRenderDbs();
  dsDbPane(false);
  $('ds-tables-head').hidden = false;
  $('ds-tables').innerHTML = '<div class="empty">Memuat…</div>';
  await Promise.all([getTables(ds.conn, dbName, force), getObjs(ds.conn, dbName, force)]);
  dsRenderTables();
}

function dsRenderTables() {
  dsKindCounts();
  const mysql = isMysqlFamily(connById(ds.conn));
  $('ds-new-table').hidden = !mysql;
  if (ds.kind !== 'TABLE') return dsRenderObjects();
  const qv = $('ds-table-filter').value.toLowerCase();
  const all = (cache.tables[ds.conn + '|' + ds.db] || []).filter((t) => !qv || t.name.toLowerCase().includes(qv));
  const base = all.filter((t) => t.table_type === 'BASE TABLE'), views = all.filter((t) => t.table_type !== 'BASE TABLE');
  $('ds-tables').innerHTML = (base.length ? base.map((t) => `
    <div class="item ${t.name === ds.table ? 'active' : ''}" data-table="${esc(t.name)}" title="${esc(t.engine)} · ~${fmt(t.rows_estimate)} baris · ${bytes(t.size_bytes)}">
      <span>▦</span><div class="grow"><div class="t">${esc(t.name)}</div></div><span class="hint">${fmt(t.rows_estimate)}</span>
    </div>`).join('') : `<div class="empty">Belum ada tabel.${mysql ? '<br>Klik <b>+ Tabel</b>.' : ''}</div>`) +
    (views.length ? `<div class="hint pad">${views.length} view — lihat tab <a data-ds-kind="VIEW">View</a>.</div>` : '');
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
  if (!isMysqlFamily(c)) {
    if (name === ds.table && ds.roTable && !ds.obj && !opts.keepFilter) return;
    if (name !== ds.table && !(await dsConfirmDiscard())) return;
    $('ds-editor').innerHTML = '<div class="card muted">Memuat struktur tabel…</div>';
    const cols = await api('list_columns', { connId: ds.conn, dbName: ds.db, table: name });
    ds.obj = null; ds.design = null; ds.base = null;
    ds.table = name;
    ds.roTable = { name, cols };
    ds.dataOffset = 0;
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
  $('ds-editor').innerHTML = '<div class="card muted">Memuat struktur tabel…</div>';
  const design = await api('designer_load', { connId: ds.conn, dbName: ds.db, table: name });
  ds.obj = null; ds.roTable = null;
  ds.table = name; ds.design = design; ds.base = JSON.stringify(design); ds.dataOffset = 0;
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
        <span class="badge" title="Edit struktur tabel via DB Designer saat ini khusus MariaDB/MySQL; edit data baris tersedia lewat SQL Query">STRUKTUR HANYA BACA</span>
        <span class="spacer"></span>
        <button class="btn ghost" id="ds-query" title="Buka SELECT tabel ini di SQL Query (bisa edit grid langsung)">⌨ Buka di SQL Query</button>
      </div>
      <div class="tabs">
        ${[['data', 'Data'], ['cols', 'Kolom', t.cols.length], ['ddl', 'DDL']]
          .map(([k, l, n]) => `<button class="tab ${ds.tab === k ? 'active' : ''}" data-tab="${k}">${l}${n != null ? `<span class="cnt">${n}</span>` : ''}</button>`).join('')}
      </div>
      <div id="ds-tab"></div>
    </div>`;
  $('ds-query').onclick = () => qOpenWith(ds.conn, ds.db, `SELECT *\nFROM ${qidFor(t.name, ds.conn)}\nLIMIT 100;`).catch(fail);
  $$('.tab', $('ds-editor')).forEach((b) => b.onclick = () => { ds.tab = b.dataset.tab; dsRenderRoTable(); });
  if (ds.tab === 'cols') {
    $('ds-tab').innerHTML = `<div class="table-wrap"><table>
      <thead><tr><th>#</th><th>Kolom</th><th>Tipe</th><th>Null</th><th>Kunci</th><th>Default</th><th>Keterangan</th></tr></thead>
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
    $('ds-tab').innerHTML = '<div class="muted">Memuat…</div>';
    try {
      const sql = await api('show_create', { connId: ds.conn, dbName: ds.db, table: t.name });
      if (ds.tab === 'ddl' && ds.roTable === t) {
        $('ds-tab').innerHTML = `<div class="pre-wrap"><pre id="ds-ddl">${esc(sql)}</pre><button class="btn small copy" id="ds-copy">Salin</button></div>`;
        $('ds-copy')?.addEventListener('click', () => copyText($('ds-ddl').textContent, 'SQL disalin.'));
      }
    } catch (e) { $('ds-tab').innerHTML = `<div class="callout err">${esc(e)}</div>`; }
  } else {
    dataView('ds-tab', t.name, () => ds.roTable === t && ds.tab === 'data', () => dsRenderRoTable());
  }
}

function dsEmptyEditor() {
  const mysql = !ds.conn || isMysqlFamily(connById(ds.conn));
  $('ds-editor').innerHTML = `<div class="card empty-state"><div class="big-ico">▦</div>
    <h2>${ds.db ? (mysql ? 'Pilih tabel di kiri, atau buat tabel baru' : 'Pilih tabel atau view di kiri') : 'Pilih database/schema di kiri'}</h2>
    <p class="muted">${ds.db ? (mysql ? 'Klik <b>+ Tabel</b> untuk membuat tabel baru.' : 'Klik nama tabel untuk melihat data, kolom, dan DDL.') : (mysql ? 'Atau klik <b>+ Database</b> untuk membuat database baru.' : '')}</p></div>`;
}

$('ds-new-table').onclick = async () => {
  if (!(await dsShow())) return;
  if (ds.kind !== 'TABLE') return dsNewObject(ds.kind).catch(fail);
  if (!(await dsConfirmDiscard())) return;
  ds.obj = null;
  const engine = ds.meta?.engines.find(([, d]) => d)?.[0] || 'InnoDB';
  ds.table = null;
  ds.design = {
    name: 'tabel_baru', original: null, engine: engine === 'InnoDB' ? 'InnoDB' : engine, collation: '', comment: '',
    columns: [newCol({ name: 'id', data_type: 'BIGINT', length: '', unsigned: true, nullable: false, default_kind: 'none', auto_increment: true })],
    indexes: [{ name: 'PRIMARY', original: null, kind: 'PRIMARY', columns: ['id'] }],
    fks: [],
  };
  ds.base = null; ds.tab = 'cols';
  dsRenderTables();
  dsRender();
  setTimeout(() => { const n = $('ds-name'); n?.focus(); n?.select(); }, 30);
};

$('ds-new-db').onclick = async () => {
  if (!ds.conn) return fail('Pilih koneksi dulu.');
  const colls = ds.meta?.collations || [];
  const pref = ['utf8mb4_unicode_ci', 'utf8mb4_general_ci'].find((c) => colls.some(([n]) => n === c)) || '';
  const ok = await dialog({
    title: 'Database baru',
    body: `<label>Nama database<input id="nd-name" placeholder="mis. my_database" autocomplete="off"></label>
      <label>Collation <span class="hint">(utf8mb4_unicode_ci disarankan untuk Laravel)</span>
        <select id="nd-coll" class="combo"><option value="">(default server)</option>${colls.map(([n, cs]) => `<option value="${esc(n)}" ${n === pref ? 'selected' : ''}>${esc(n)} — ${esc(cs)}</option>`).join('')}</select></label>`,
    yes: 'Buat Database',
    onOpen: () => enhanceCombo($('nd-coll')),
  });
  if (!ok) return;
  const name = $('nd-name').value.trim();
  if (!name) return fail('Nama database wajib diisi.');
  try {
    await api('create_database', { connId: ds.conn, name, collation: $('nd-coll').value });
    toast(`Database ${name} dibuat.`, 'ok');
    await getDbs(ds.conn, true);
    delete cache.dbs[ds.conn];
    await getDbs(ds.conn, true);
    dsRenderDbs();
    await dsSelectDb(name, true);
  } catch (e) { fail(e); }
};

async function dsDropDb(name) {
  const tables = await getTables(ds.conn, name).catch(() => []);
  const ok = await dialog({
    title: `Hapus database ${name}?`,
    body: `<div class="callout err">⚠ Database <b>${esc(name)}</b> beserta <b>${fmt(tables.length)} tabel/view dan SELURUH datanya</b> akan dihapus permanen. Tidak bisa dibatalkan.</div>`,
    typeWord: name, yes: 'Hapus Database', danger: true,
  });
  if (!ok) return;
  await api('drop_database', { connId: ds.conn, name, confirm: name });
  toast(`Database ${name} dihapus.`, 'ok');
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
        <input class="name" id="ds-name" value="${esc(d.name)}" title="Nama tabel">
        ${isNew ? '<span class="badge ok">BARU</span>' : `<span class="badge">${esc(d.engine)}</span>`}
        <span class="dirty-dot" id="ds-dirty"></span>
        <span class="spacer"></span>
        <button class="btn" id="ds-revert" title="Kembalikan ke struktur di server">↺ Batalkan perubahan</button>
        ${isNew ? '' : '<button class="btn ghost" id="ds-query" title="Buka SELECT tabel ini di SQL Query">⌨ Query</button><button class="btn danger ghost" id="ds-drop">Hapus tabel</button>'}
        <button class="btn primary" id="ds-save">Simpan <kbd>⌘S</kbd></button>
      </div>
      <div class="tabs">
        ${[['cols', 'Kolom', d.columns.length], ['idx', 'Index', nIdx], ['fk', 'Foreign Key', nFk], ['opt', 'Opsi'], ['ddl', 'DDL'], ['data', 'Data']]
          .map(([k, l, n]) => `<button class="tab ${ds.tab === k ? 'active' : ''}" data-tab="${k}" ${isNew && k === 'data' ? 'disabled' : ''}>${l}${n != null ? `<span class="cnt">${n}</span>` : ''}</button>`).join('')}
      </div>
      <div id="ds-tab"></div>
    </div>`;
  $('ds-name').addEventListener('input', (e) => { d.name = e.target.value; dsDirty(); });
  $('ds-revert').onclick = async () => {
    if (!isDirty()) return toast('Tidak ada perubahan.');
    if (!(await dialog({ title: 'Batalkan semua perubahan?', body: '<p>Desain dikembalikan seperti di server (atau draf dihapus bila tabel baru).</p>', yes: 'Batalkan perubahan', danger: true }))) return;
    if (isNew) { ds.design = null; ds.base = null; dsEmptyEditor(); return; }
    ds.design = JSON.parse(ds.base); dsRender();
  };
  $('ds-save').onclick = () => dsSave();
  if (!isNew) {
    $('ds-drop').onclick = () => dsDropTable().catch(fail);
    $('ds-query').onclick = () => qOpenWith(ds.conn, ds.db, `SELECT *\nFROM ${qidFor(d.original, ds.conn)}\nLIMIT 100;`).catch(fail);
  }
  $$('.tab', $('ds-editor')).forEach((b) => b.onclick = () => { if (b.disabled) return; ds.tab = b.dataset.tab; dsRender(); });
  dsDirty();
  ({ cols: dsRenderCols, idx: dsRenderIdx, fk: dsRenderFk, opt: dsRenderOpt, ddl: dsRenderDdl, data: dsRenderData })[ds.tab]();
}

function dsDirty() {
  const el = $('ds-dirty');
  if (!el) return;
  const cur = ds.obj || ds.design;
  el.textContent = cur && isDirty() ? (cur.original ? '● belum disimpan' : '● draf belum dibuat') : '';
}

/* ---------- Tab Kolom ---------- */
function typeOptions(cur) {
  const known = new Set(TYPE_GROUPS.flatMap(([, t]) => t));
  const extra = cur && !known.has(cur) ? `<option selected>${esc(cur)}</option>` : '';
  return extra + TYPE_GROUPS.map(([g, ts]) => `<optgroup label="${g}">${ts.map((t) => `<option ${t === cur ? 'selected' : ''}>${t}</option>`).join('')}</optgroup>`).join('');
}
const pkCols = () => ds.design.indexes.find((i) => i.kind === 'PRIMARY')?.columns.map((c) => c.replace(/\(\d+\)$/, '')) || [];
function baseCol(c) {
  if (!ds.base || !c.original) return null;
  return JSON.parse(ds.base).columns.find((x) => x.name === c.original) || null;
}

function dsRenderCols() {
  const d = ds.design;
  const pk = pkCols();
  $('ds-tab').innerHTML = `
    <div class="actions tight" style="margin-bottom:10px">
      <button class="btn small primary" id="ds-add-col">+ Kolom</button>
      <button class="btn small" id="ds-add-ts" title="created_at & updated_at (TIMESTAMP NULL)">+ timestamps (Laravel)</button>
      <button class="btn small" id="ds-add-sd" title="deleted_at (TIMESTAMP NULL)">+ soft delete</button>
    </div>
    <div class="table-wrap">
    <table class="grid-edit">
      <thead><tr><th></th><th>Nama</th><th>Tipe</th><th>Panjang / Nilai</th><th title="Unsigned (angka tanpa minus)">Unsigned</th><th title="Boleh NULL (kosong)">Null</th><th>Default</th><th title="Auto increment">AI</th><th title="Primary key">PK</th><th>Komentar</th><th></th></tr></thead>
      <tbody id="ds-cols">${d.columns.map((c, i) => {
        const b = baseCol(c);
        const cls = c.generated ? 'locked' : !c.original ? 'new' : b && JSON.stringify(b) !== JSON.stringify(c) ? 'changed' : '';
        const t = (c.data_type || '').toUpperCase();
        const dis = c.generated ? 'disabled' : '';
        return `<tr data-i="${i}" class="${cls}">
          <td><div class="move"><button data-a="up" title="Naik" ${dis}>▲</button><button data-a="down" title="Turun" ${dis}>▼</button></div></td>
          <td><input class="nm" data-f="name" value="${esc(c.name)}" placeholder="nama_kolom" ${dis}>${c.generated ? '<div><span class="badge">GENERATED</span></div>' : ''}</td>
          <td><select data-f="data_type" ${dis}>${typeOptions(t)}</select></td>
          <td><input class="len" data-f="length" value="${esc(c.length)}" placeholder="${esc(LEN_HINT[t] || '')}" ${dis}></td>
          <td class="c"><input type="checkbox" data-f="unsigned" ${c.unsigned ? 'checked' : ''} ${NUMERIC.includes(t) ? dis : 'disabled'}></td>
          <td class="c"><input type="checkbox" data-f="nullable" ${c.nullable ? 'checked' : ''} ${pk.includes(c.name) ? 'disabled title="Kolom primary key tidak boleh NULL"' : dis}></td>
          <td><div class="def-cell">
            <select data-f="default_kind" ${dis}>
              <option value="none" ${c.default_kind === 'none' ? 'selected' : ''}>Tidak ada</option>
              <option value="null" ${c.default_kind === 'null' ? 'selected' : ''} ${c.nullable ? '' : 'disabled'}>NULL</option>
              <option value="value" ${c.default_kind === 'value' ? 'selected' : ''}>Nilai</option>
              <option value="expr" ${c.default_kind === 'expr' ? 'selected' : ''}>Ekspresi</option>
            </select>
            ${c.default_kind === 'value' || c.default_kind === 'expr' ? `<input data-f="default_value" value="${esc(c.default_value)}" placeholder="${c.default_kind === 'expr' ? 'CURRENT_TIMESTAMP' : 'nilai'}" ${dis}>` : ''}
            ${DATETIME.includes(t) ? `<label class="check small" title="ON UPDATE CURRENT_TIMESTAMP"><input type="checkbox" data-f="on_update" ${c.on_update ? 'checked' : ''} ${dis}>on update</label>` : ''}
          </div></td>
          <td class="c"><input type="checkbox" data-f="auto_increment" ${c.auto_increment ? 'checked' : ''} ${NUMERIC.includes(t) && !['DECIMAL', 'NUMERIC', 'FLOAT', 'DOUBLE', 'REAL'].includes(t) ? dis : 'disabled'}></td>
          <td class="c"><input type="checkbox" data-f="pk" ${pk.includes(c.name) ? 'checked' : ''} ${dis}></td>
          <td><input data-f="comment" value="${esc(c.comment)}" placeholder="—" ${dis}></td>
          <td><button class="btn icon ghost danger" data-a="del" title="Hapus kolom">✕</button></td>
        </tr>`;
      }).join('')}</tbody>
    </table></div>
    <div class="legend"><span class="l-new">kolom baru</span><span class="l-chg">kolom diubah</span><span>Perubahan baru berlaku setelah <b>Simpan</b>.</span></div>`;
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
    added ? dsRender() : toast('created_at & updated_at sudah ada.');
  };
  $('ds-add-sd').onclick = () => {
    if (d.columns.some((c) => c.name === 'deleted_at')) return toast('deleted_at sudah ada.');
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
      c.length = LEN_DEFAULT[t] ?? (['ENUM', 'SET', 'VARCHAR', 'CHAR', 'DECIMAL'].includes(t) ? c.length : '');
      if (!NUMERIC.includes(t)) { c.unsigned = false; c.auto_increment = false; c.zerofill = false; }
      if (!DATETIME.includes(t)) c.on_update = '';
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
        d.columns.forEach((x) => { if (x !== c) x.auto_increment = false; });
        c.nullable = false; c.default_kind = 'none';
        if (!d.indexes.some((x) => x.columns[0]?.replace(/\(\d+\)$/, '') === c.name)) dsSetPk(c.name, true);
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
      if (d.columns.length === 1) return toast('Tabel butuh minimal 1 kolom.', 'err');
      d.columns.splice(i, 1);
      const before = d.indexes.length + d.fks.length;
      d.indexes.forEach((x) => (x.columns = x.columns.filter((n) => n.replace(/\(\d+\)$/, '') !== c.name)));
      d.indexes = d.indexes.filter((x) => x.columns.length);
      d.fks = d.fks.filter((fk) => !fk.columns.includes(c.name));
      if (c.original) toast(`Kolom ${c.name} akan dihapus saat disimpan${before !== d.indexes.length + d.fks.length ? ' (index/FK terkait ikut dilepas)' : ''}.`);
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
  return `<div class="chips">${list.map((c, j) => `<span class="chip"><span class="ord">${j + 1}.</span>${esc(c)}<button data-rm="${key}" data-o="${owner}" data-j="${j}" title="Hapus">✕</button></span>`).join('')}
    <select data-add="${key}" data-o="${owner}" style="max-width:150px"><option value="">+ kolom</option>${ds.design.columns.filter((c) => !list.some((x) => x.replace(/\(\d+\)$/, '') === c.name)).map((c) => `<option>${esc(c.name)}</option>`).join('')}</select></div>`;
}

function dsRenderIdx() {
  const d = ds.design;
  $('ds-tab').innerHTML = `
    <div class="actions tight" style="margin-bottom:10px"><button class="btn small primary" id="ds-add-idx">+ Index</button>
      <span class="hint">Index mempercepat pencarian. UNIQUE menolak nilai kembar. Prefix panjang (mis. <code>nama(20)</code>) dipertahankan dari server.</span></div>
    <div class="table-wrap"><table class="grid-edit">
      <thead><tr><th>Nama</th><th>Jenis</th><th>Kolom (berurutan)</th><th></th></tr></thead>
      <tbody id="ds-idx">${d.indexes.map((x, i) => `<tr data-i="${i}" class="${x.original ? '' : 'new'}">
        <td><input class="nm" data-f="name" value="${esc(x.name)}" ${x.kind === 'PRIMARY' ? 'disabled' : ''}></td>
        <td><select data-f="kind">${['PRIMARY', 'UNIQUE', 'INDEX', 'FULLTEXT', 'SPATIAL'].map((k) => `<option ${k === x.kind ? 'selected' : ''} ${k === 'PRIMARY' && x.kind !== 'PRIMARY' && d.indexes.some((y) => y.kind === 'PRIMARY') ? 'disabled' : ''}>${k}</option>`).join('')}</select></td>
        <td>${colChips(x.columns, i, 'idx')}</td>
        <td><button class="btn icon ghost danger" data-del="${i}" title="Hapus index">✕</button></td>
      </tr>`).join('') || '<tr><td colspan="4" class="muted">Belum ada index.</td></tr>'}</tbody>
    </table></div>`;
  enhanceNames($('ds-idx'), 'select[data-add]', 150);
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
    else if (el.dataset.f === 'kind') { d.indexes[i].kind = el.value; if (el.value === 'PRIMARY') d.indexes[i].name = 'PRIMARY'; else if (d.indexes[i].name === 'PRIMARY') d.indexes[i].name = `idx_${d.name}`; }
    else return;
    dsRender();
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
  const rules = ['RESTRICT', 'CASCADE', 'SET NULL', 'NO ACTION'];
  const refs = await Promise.all(d.fks.map((f) => refColumns(f.ref_table).catch(() => [])));
  if (ds.tab !== 'fk') return;
  $('ds-tab').innerHTML = `
    <div class="actions tight" style="margin-bottom:10px"><button class="btn small primary" id="ds-add-fk">+ Foreign Key</button>
      <span class="hint">Menjaga relasi antar tabel. Saat disimpan, server memeriksa seluruh data; gagal bila ada baris yatim (data tidak diubah).</span></div>
    <div class="table-wrap"><table class="grid-edit">
      <thead><tr><th>Nama</th><th>Kolom</th><th>Tabel referensi</th><th>Kolom referensi</th><th>ON DELETE</th><th>ON UPDATE</th><th></th></tr></thead>
      <tbody id="ds-fk">${d.fks.map((f, i) => `<tr data-i="${i}" class="${f.original ? '' : 'new'}">
        <td><input class="nm" data-f="name" value="${esc(f.name)}"></td>
        <td>${colChips(f.columns, i, 'fkc')}</td>
        <td><select data-f="ref_table"><option value="">— pilih —</option>${[...new Set([...tables, f.ref_table].filter(Boolean))].map((t) => `<option ${t === f.ref_table ? 'selected' : ''}>${esc(t)}</option>`).join('')}</select></td>
        <td><div class="chips">${f.ref_columns.map((c, j) => `<span class="chip"><span class="ord">${j + 1}.</span>${esc(c)}<button data-rmref="${i}" data-j="${j}">✕</button></span>`).join('')}
          <select data-addref="${i}" style="max-width:150px"><option value="">+ kolom</option>${refs[i].map((c) => `<option>${esc(c)}</option>`).join('')}</select></div></td>
        <td><select data-f="on_delete">${rules.map((r) => `<option ${r === (f.on_delete || 'RESTRICT') ? 'selected' : ''}>${r}</option>`).join('')}</select></td>
        <td><select data-f="on_update">${rules.map((r) => `<option ${r === (f.on_update || 'RESTRICT') ? 'selected' : ''}>${r}</option>`).join('')}</select></td>
        <td><button class="btn icon ghost danger" data-del="${i}">✕</button></td>
      </tr>`).join('') || '<tr><td colspan="7" class="muted">Belum ada foreign key.</td></tr>'}</tbody>
    </table></div>`;
  enhanceNames($('ds-fk'), 'select[data-add], select[data-addref]', 150);
  enhanceNames($('ds-fk'), 'select[data-f="ref_table"]');
  $('ds-add-fk').onclick = () => {
    let n = 1;
    while (d.fks.some((f) => f.name === `fk_${d.name}_${n}`)) n++;
    d.fks.push({ name: `fk_${d.name}_${n}`, original: null, columns: [], ref_table: '', ref_columns: [], on_delete: 'RESTRICT', on_update: 'RESTRICT' });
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
  const engines = [...new Set([...m.engines.map(([e]) => e), d.engine].filter(Boolean))];
  $('ds-tab').innerHTML = `
    <div class="grid3">
      <label>Engine <span class="hint">InnoDB disarankan</span><select id="ds-engine">${engines.map((e) => `<option ${e === d.engine ? 'selected' : ''}>${esc(e)}</option>`).join('')}</select></label>
      <label>Collation default <span class="hint">untuk kolom teks baru</span><select id="ds-coll" class="combo"><option value="">(ikut default database)</option>${m.collations.map(([n, cs]) => `<option value="${esc(n)}" ${n === d.collation ? 'selected' : ''}>${esc(n)} — ${esc(cs)}</option>`).join('')}</select></label>
      <label>Komentar tabel<input id="ds-comment" value="${esc(d.comment)}" placeholder="keterangan tabel"></label>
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
  $('ds-tab').innerHTML = '<div class="muted">Memuat…</div>';
  let html;
  try {
    if (d.original && !isDirty()) {
      const sql = await api('show_create', { connId: ds.conn, dbName: ds.db, table: d.original });
      html = `<p class="hint">Struktur saat ini di server (<code>SHOW CREATE TABLE</code>):</p><div class="pre-wrap"><pre id="ds-ddl">${esc(sql)}</pre><button class="btn small copy" id="ds-copy">Salin</button></div>`;
    } else {
      const p = await api('designer_plan', { connId: ds.conn, dbName: ds.db, design: d });
      html = `<p class="hint">${d.original ? 'SQL yang akan dijalankan untuk perubahan saat ini:' : 'SQL untuk membuat tabel ini:'}</p>
        <div class="pre-wrap"><pre id="ds-ddl">${esc(p.statements.join(';\n\n') + (p.statements.length ? ';' : '-- tidak ada perubahan'))}</pre><button class="btn small copy" id="ds-copy">Salin</button></div>`;
    }
  } catch (e) { html = `<div class="callout err">${esc(e)}</div>`; }
  if (ds.tab !== 'ddl') return;
  $('ds-tab').innerHTML = html;
  $('ds-copy')?.addEventListener('click', () => navigator.clipboard.writeText($('ds-ddl').textContent).then(() => toast('SQL disalin.'), () => fail('Gagal menyalin.')));
}

async function dsRenderData() {
  const d = ds.design;
  if (!d.original) { $('ds-tab').innerHTML = '<div class="muted">Simpan tabel dulu untuk melihat data.</div>'; return; }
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
    h.title = 'Seret untuk mengubah lebar kolom';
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
  const def = `${dir ? dir.replace(/\/$/, '') + '/' : ''}${clean}_${dumpStamp()}.${fileFmt}`;
  const filters = fileFmt === 'xlsx' ? [{ name: 'Excel (.xlsx)', extensions: ['xlsx'] }] : [{ name: 'CSV (.csv)', extensions: ['csv'] }];
  const picked = await nativeFileDialog('save', { title: `Simpan sebagai ${fileFmt.toUpperCase()}`, defaultPath: def, filters });
  if (picked) return picked;
  const ok = await dialog({
    title: `Simpan sebagai ${fileFmt.toUpperCase()}`,
    body: trPathField('txp-path', def),
    yes: 'Simpan',
  });
  if (!ok) return null;
  const p = $('txp-path').value.trim();
  if (!p) throw 'Path file wajib diisi.';
  return p;
}

async function exportRowsViaDialog(fileFmt, columns, rows, baseName) {
  const path = await pickSaveTabularPath(fileFmt, baseName);
  if (!path) return;
  let r;
  try {
    r = await api('export_rows_tabular', { spec: { path, format: fileFmt, sheet_name: baseName || 'Hasil', delimiter: ',', bom: true, columns, rows, overwrite: false } });
  } catch (e) {
    if (!/sudah ada/.test(String(e))) throw e;
    if (!(await dialog({ title: 'Timpa file?', body: `<p>${esc(String(e))} Timpa file tersebut?</p>`, yes: 'Timpa', danger: true }))) return;
    r = await api('export_rows_tabular', { spec: { path, format: fileFmt, sheet_name: baseName || 'Hasil', delimiter: ',', bom: true, columns, rows, overwrite: true } });
  }
  toast(`${fmt(r.rows)} baris diekspor ke ${r.path} (${bytes(r.bytes)}).`, 'ok');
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
    if (!/sudah ada/.test(String(e))) throw e;
    hideProgress();
    if (!(await dialog({ title: 'Timpa file?', body: `<p>${esc(String(e))} Timpa file tersebut?</p>`, yes: 'Timpa', danger: true }))) return;
    showProgress(`Export ${fileFmt.toUpperCase()}…`, `${dbName}.${table}`);
    r = await api('export_table_tabular', { spec: { ...spec, overwrite: true } });
  } finally {
    hideProgress();
  }
  toast(`${fmt(r.rows)} baris (${fmt(r.columns)} kolom) diekspor ke ${r.path} (${bytes(r.bytes)}).`, 'ok');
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

async function dataView(targetId, table, stillHere, rerender) {
  const limit = ls.get('data.limit', 100);
  $(targetId).innerHTML = '<div class="muted">Memuat data…</div>';
  let page;
  try {
    page = await api('table_data', {
      connId: ds.conn, dbName: ds.db, table, offset: ds.dataOffset, limit,
      sortCol: ds.dataSortCol, sortDir: ds.dataSortDir,
      filterCol: ds.dataFilterCol, filterOp: ds.dataFilterOp, filterVal: ds.dataFilterVal,
    });
  } catch (e) { $(targetId).innerHTML = `<div class="callout err">${esc(e)}</div>`; return; }
  if (!stillHere() || !$(targetId)) return;
  const est = (cache.tables[ds.conn + '|' + ds.db] || []).find((t) => t.name === table)?.rows_estimate;
  const types = Object.fromEntries((ds.design?.columns || []).map((c) => [c.name, c.data_type + (c.length ? `(${c.length})` : '')]));
  const num = numericCols(page.columns, page.rows);
  const from = page.rows.length ? page.offset + 1 : 0, to = page.offset + page.rows.length;
  const hasFilter = !!(ds.dataFilterVal || ds.dataFilterOp === 'is_null' || ds.dataFilterOp === 'not_null');
  const fops = [
    ['contains', 'mengandung'],
    ['starts', 'diawali'],
    ['eq', 'sama dengan (=)'],
    ['neq', 'tidak sama (!=)'],
    ['gt', 'lebih dari (>)'],
    ['lt', 'kurang dari (<)'],
    ['is_null', 'IS NULL'],
    ['not_null', 'IS NOT NULL'],
  ];
  const needVal = ds.dataFilterOp !== 'is_null' && ds.dataFilterOp !== 'not_null';
  $(targetId).innerHTML = `
    <div class="data-filter-bar">
      <select id="ds-fcol" title="Kolom filter">
        <option value="">Semua kolom</option>
        ${page.columns.map((c) => `<option value="${esc(c)}" ${c === ds.dataFilterCol ? 'selected' : ''}>${esc(c)}</option>`).join('')}
      </select>
      <select id="ds-fop" title="Operator filter">
        ${fops.map(([k, l]) => `<option value="${k}" ${k === ds.dataFilterOp ? 'selected' : ''}>${l}</option>`).join('')}
      </select>
      <input id="ds-fval" value="${esc(ds.dataFilterVal)}" placeholder="Nilai filter…" ${needVal ? '' : 'hidden'}>
      <button class="btn small primary" type="button" id="ds-fapply">Terapkan</button>
      <button class="btn small ghost" type="button" id="ds-freset" ${hasFilter || ds.dataSortCol ? '' : 'disabled'}>Reset</button>
      ${page.total_filtered != null ? `<span class="badge info">${fmt(page.total_filtered)} cocok</span>` : ''}
    </div>
    <div class="data-bar">
      <button class="btn small" id="ds-prev" ${ds.dataOffset ? '' : 'disabled'} title="Halaman sebelumnya">←</button>
      <span class="small"><b>${fmt(from)}–${fmt(to)}</b>${page.total_filtered != null ? ` <span class="muted">dari ${fmt(page.total_filtered)} cocok</span>` : est ? ` <span class="muted">dari ±${fmt(Math.max(est, to))} baris</span>` : ''}</span>
      <button class="btn small" id="ds-next" ${page.has_more ? '' : 'disabled'} title="Halaman berikutnya">→</button>
      <label class="inline-label small muted">per halaman
        <select id="ds-limit" class="slim-select">${[50, 100, 250, 500, 1000].map((n) => `<option ${n === limit ? 'selected' : ''}>${n}</option>`).join('')}</select>
      </label>
      <span class="spacer"></span>
      <span class="badge" title="Tab ini hanya membaca data">HANYA BACA</span>
      <button class="btn small" id="ds-copy-page" ${page.rows.length ? '' : 'disabled'}>Salin halaman</button>
      <button class="btn small" id="ds-exp-csv" title="Ekspor seluruh hasil tabel/filter ini ke CSV">CSV</button>
      <button class="btn small" id="ds-exp-xlsx" title="Ekspor seluruh hasil tabel/filter ini ke Excel (.xlsx)">Excel</button>
      <button class="btn small" id="ds-open-query" title="Buka di SQL Query — data bisa diedit langsung di grid">⌨ Buka di SQL Query</button>
    </div>
    <div class="table-wrap data"><table class="data-table">
      <thead><tr><th class="rn">#</th>${page.columns.map((c, i) => {
        const ind = page.sort_col === c ? `<span class="sort-ind">${page.sort_dir === 'DESC' ? '▼' : '▲'}</span>` : '';
        return `<th class="sortable ${num[i] ? 'num' : ''}" data-sort="${esc(c)}" title="${esc((types[c] ? types[c] + ' · ' : '') + 'Klik untuk urutkan')}">${esc(c)}${ind}${types[c] ? `<span class="ty">${esc(types[c].toLowerCase())}</span>` : ''}</th>`;
      }).join('')}</tr></thead>
      <tbody>${page.rows.map((r, i) => `<tr><td class="rn">${fmt(page.offset + i + 1)}</td>${r.map((v, c) => dataCell(v, num[c], '', `data-dr="${i}" data-dc="${c}"`)).join('')}</tr>`).join('') || `<tr><td colspan="${page.columns.length + 1}" class="muted">Tidak ada data.</td></tr>`}</tbody>
    </table></div>
    <div class="hint small" style="margin-top:6px" data-i18n="val.inspect_hint">${esc(tt('val.inspect_hint', null, 'Klik sel untuk inspeksi JSON/teks lengkap'))}</div>`;

  const dt = $(targetId).querySelector('table.data-table');
  attachColResize(dt);
  dt.querySelector('tbody')?.addEventListener('click', (e) => {
    if (window.getSelection()?.toString()) return;
    const td = e.target.closest('td[data-dr]');
    if (!td) return;
    const r = Number(td.dataset.dr), c = Number(td.dataset.dc);
    openValueInspector({
      col: page.columns[c],
      rowNum: page.offset + r + 1,
      value: page.rows[r]?.[c] ?? null,
      editable: false,
      td,
    });
  });
  $$('th[data-sort]', dt).forEach((th) => th.addEventListener('click', (e) => {
    if (e.target.closest('.col-resizer') || dt._wasResizing?.()) return;
    const col = th.dataset.sort;
    if (ds.dataSortCol !== col) { ds.dataSortCol = col; ds.dataSortDir = 'ASC'; }
    else if (ds.dataSortDir === 'ASC') { ds.dataSortDir = 'DESC'; }
    else { ds.dataSortCol = ''; ds.dataSortDir = ''; }
    ds.dataOffset = 0;
    rerender();
  }));

  const applyFilter = () => {
    ds.dataFilterCol = $('ds-fcol').value;
    ds.dataFilterOp = $('ds-fop').value;
    ds.dataFilterVal = $('ds-fval').value;
    ds.dataOffset = 0;
    rerender();
  };
  $('ds-fop').onchange = () => {
    const op = $('ds-fop').value;
    const need = op !== 'is_null' && op !== 'not_null';
    $('ds-fval').hidden = !need;
    if (!need) { ds.dataFilterCol = $('ds-fcol').value; ds.dataFilterOp = op; ds.dataOffset = 0; rerender(); }
  };
  $('ds-fapply').onclick = applyFilter;
  $('ds-fval').addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.preventDefault(); applyFilter(); } });
  $('ds-freset').onclick = () => {
    ds.dataSortCol = ''; ds.dataSortDir = ''; ds.dataFilterCol = ''; ds.dataFilterOp = 'contains'; ds.dataFilterVal = '';
    ds.dataOffset = 0;
    rerender();
  };

  $('ds-prev').onclick = () => { ds.dataOffset = Math.max(0, ds.dataOffset - limit); rerender(); };
  $('ds-next').onclick = () => { ds.dataOffset += limit; rerender(); };
  $('ds-limit').onchange = (e) => { ls.set('data.limit', Number(e.target.value)); ds.dataOffset = 0; rerender(); };
  $('ds-copy-page').onclick = () => {
    const clean = (v) => (v == null ? 'NULL' : String(v).replace(/[\t\n\r]/g, ' '));
    const tsv = [page.columns.join('\t'), ...page.rows.map((r) => r.map(clean).join('\t'))].join('\n');
    navigator.clipboard.writeText(tsv).then(() => toast(`${fmt(page.rows.length)} baris disalin — bisa ditempel ke Excel/Numbers.`), () => fail('Gagal menyalin.'));
  };
  const expOpts = { sort_col: ds.dataSortCol, sort_dir: ds.dataSortDir, filter_col: ds.dataFilterCol, filter_op: ds.dataFilterOp, filter_val: ds.dataFilterVal };
  $('ds-exp-csv').onclick = () => safe(() => exportTableViaDialog('csv', ds.conn, ds.db, table, expOpts))();
  $('ds-exp-xlsx').onclick = () => safe(() => exportTableViaDialog('xlsx', ds.conn, ds.db, table, expOpts))();
  $('ds-open-query').onclick = () => qOpenWith(ds.conn, ds.db, `SELECT *\nFROM ${qidFor(table, ds.conn)}\nLIMIT ${limit} OFFSET ${ds.dataOffset};`).catch(fail);
}

/* ---------- Simpan ---------- */
async function dsSave() {
  document.activeElement?.blur?.();
  const d = ds.design;
  if (!d) return;
  const btn = $('ds-save');
  await busy(btn, async () => {
    const p = await api('designer_plan', { connId: ds.conn, dbName: ds.db, design: d });
    if (!p.statements.length) { toast('Tidak ada perubahan untuk disimpan.'); return; }
    const icon = { danger: '⛔', warn: '⚠', info: 'ℹ' };
    const ok = await dialog({
      title: d.original ? `Simpan perubahan ${d.name}?` : `Buat tabel ${d.name}?`,
      wide: true,
      body: `${p.warnings.length ? `<div class="issues" style="margin-bottom:10px">${p.warnings.map((w) => `<div class="issue ${w.level === 'danger' ? 'error' : w.level}" style="grid-template-columns:24px 1fr"><span>${icon[w.level]}</span><span>${esc(w.message)}</span></div>`).join('')}</div>` : ''}
        <p class="small muted">SQL yang akan dijalankan di <b>${esc(ds.db)}</b> (strict mode):</p>
        <pre>${esc(p.statements.join(';\n\n') + ';')}</pre>`,
      ack: p.needs_confirm ? 'Saya paham perubahan ini bisa menghapus/mengubah data dan sudah memiliki backup.' : null,
      yes: d.original ? 'Jalankan perubahan' : 'Buat tabel',
      danger: p.needs_confirm,
    });
    if (!ok) return;
    const r = await api('designer_apply', { connId: ds.conn, dbName: ds.db, design: d, expected: p.statements, confirm: p.needs_confirm });
    dropTableCache(ds.conn, ds.db);
    if (r.error) {
      await dialog({
        title: 'Perubahan gagal', wide: true, hideNo: true, yes: 'Tutup',
        body: `<div class="callout err"><b>Error dari server:</b> ${esc(r.error)}</div>
          ${r.executed.length ? `<p class="small"><b>${r.executed.length} perintah sebelumnya SUDAH berlaku</b> (DDL tidak bisa di-rollback):</p><pre>${esc(r.executed.join(';\n\n'))}</pre>` : '<p class="small">Tidak ada perubahan yang berlaku — struktur & data tetap seperti semula.</p>'}
          <p class="small"><b>Perintah yang gagal:</b></p><pre>${esc(r.failed_statement || '')}</pre>`,
      });
      if (r.executed.length && d.original) { await getTables(ds.conn, ds.db, true); dsRenderTables(); }
      if (r.executed.length) { const name = r.executed.some((s) => s.startsWith('RENAME TABLE')) ? d.name : d.original; if (name) { ds.design = null; await dsOpenTable(name); } }
      return;
    }
    toast(d.original ? `Perubahan ${d.name} tersimpan.` : `Tabel ${d.name} dibuat.`, 'ok');
    await getTables(ds.conn, ds.db, true);
    ds.design = null; ds.base = null; ds.table = null;
    await dsOpenTable(d.name);
  });
}

async function dsDropTableNamed(tableName) {
  if (!tableName || !ds.conn || !ds.db) return;
  if (ds.table === tableName && isDirty() && !(await dsConfirmDiscard())) return;
  const t = (cache.tables[ds.conn + '|' + ds.db] || []).find((x) => x.name === tableName);
  const ok = await dialog({
    title: `Hapus tabel ${tableName}?`,
    body: `<div class="callout err">⚠ Tabel <b>${esc(ds.db)}.${esc(tableName)}</b>${t ? ` (~${fmt(t.rows_estimate)} baris)` : ''} beserta seluruh datanya akan dihapus permanen.</div>`,
    typeWord: tableName, yes: 'Hapus Tabel', danger: true,
  });
  if (!ok) return;
  await api('drop_table', { connId: ds.conn, dbName: ds.db, table: tableName, confirm: tableName });
  toast(`Tabel ${tableName} dihapus.`, 'ok');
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
    pop.innerHTML = ac.items.map((it, i) => `<div class="ac-item ${i === ac.sel ? 'active' : ''}" data-i="${i}" role="option"><span class="ac-k ac-${it.kind}">${AC_ICON[it.kind]}</span><span class="ac-l">${acMark(it.label, ac.prefix)}</span><span class="ac-d">${esc(it.detail || AC_KIND[it.kind])}</span></div>`).join('')
      + '<div class="ac-foot">↵ / Tab pilih · ↑↓ pindah · Esc tutup</div>';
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
    if (e.metaKey || ['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(e.key)) acClose();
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
    if (e.metaKey && e.key === 'Enter') { e.preventDefault(); e.stopPropagation(); (e.shiftKey ? onRunAll : onRun)?.(); return; }
    if (e.metaKey && e.key.toLowerCase() === 's' && onSave) { e.preventDefault(); e.stopPropagation(); onSave(); return; }
    if (e.metaKey && e.shiftKey && !e.altKey && e.key.toLowerCase() === 'f') {
      e.preventDefault();
      e.stopPropagation();
      const did = formatSqlInEditor();
      toast(tt(did ? 'q.formatted' : 'q.format_noop', null, did ? 'SQL dirapikan.' : 'SQL sudah rapi.'), did ? 'ok' : '');
      return;
    }
    if (e.metaKey && e.key === '/') {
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
    if (e.key === 'Enter' && !e.metaKey && !e.shiftKey && !e.altKey) {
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
const AC_KIND = { kw: 'kata kunci', fn: 'fungsi', db: 'database', tbl: 'tabel', view: 'view', col: 'kolom', alias: 'alias' };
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
  const pushTables = (list, rank) => list.forEach((t) => push(t.name, t.table_type === 'VIEW' ? 'view' : 'tbl', rank, { insert: sqlIdent(t.name), detail: t.table_type === 'VIEW' ? 'view' : `tabel · ~${fmt(t.rows_estimate)} baris` }));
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
const KIND_LABEL = { TABLE: 'Tabel', VIEW: 'View', FUNCTION: 'Fungsi', PROCEDURE: 'Prosedur' };
const KIND_SHORT = { ...KIND_LABEL, PROCEDURE: 'Proc' };   /* segmen explorer: muat dalam satu baris */
const OBJ_TEMPLATE = {
  VIEW: (t) => `CREATE VIEW \`v_baru\` AS\nSELECT\n  *\nFROM ${qid(t || 'nama_tabel')}`,
  FUNCTION: () => 'CREATE FUNCTION `fn_baru`(p_nilai INT)\nRETURNS INT\nDETERMINISTIC\nBEGIN\n  -- tulis logika di sini\n  RETURN p_nilai * 2;\nEND',
  PROCEDURE: () => 'CREATE PROCEDURE `sp_baru`(IN p_id INT)\nBEGIN\n  -- tulis logika di sini\n  SELECT p_id;\nEND',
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
  const mysql = isMysqlFamily(connById(ds.conn));
  $('ds-tables').innerHTML = list.length ? list.map((o) => `
    <div class="item ${o.name === cur ? 'active' : ''}" data-obj="${esc(o.name)}" data-kind="${o.kind}" title="${esc([o.detail, o.definer && 'DEFINER ' + o.definer, o.comment].filter(Boolean).join(' · '))}">
      <span>${icon}</span><div class="grow"><div class="t">${esc(o.name)}</div></div>
    </div>`).join('') : `<div class="empty">Belum ada ${KIND_LABEL[ds.kind].toLowerCase()}.${mysql ? `<br>Klik <b>+ ${KIND_LABEL[ds.kind]}</b>.` : ''}</div>`;
}

async function dsOpenObject(kind, name) {
  if (!(await dsShow())) return;
  if (ds.obj && ds.obj.original === name && ds.obj.kind === kind) return;
  if (!(await dsConfirmDiscard())) return;
  $('ds-editor').innerHTML = '<div class="card muted">Memuat definisi…</div>';
  const sql = await api('object_ddl', { connId: ds.conn, dbName: ds.db, kind, name });
  const info = (cache.objs[ds.conn + '|' + ds.db] || []).find((o) => o.kind === kind && o.name === name);
  const ro = !isMysqlFamily(connById(ds.conn));
  ds.design = null; ds.roTable = null; ds.base = null; ds.table = null; ds.dataOffset = 0;
  ds.obj = { kind, original: name, sql, base: sql, strip: false, info, tab: ro ? 'data' : 'def', ro };
  dsRenderTables();
  dsRenderObj();
}

async function dsNewObject(kind) {
  if (!(await dsConfirmDiscard())) return;
  const firstTable = (cache.tables[ds.conn + '|' + ds.db] || []).find((t) => t.table_type === 'BASE TABLE')?.name;
  const sql = OBJ_TEMPLATE[kind](firstTable);
  ds.design = null; ds.roTable = null; ds.base = null; ds.table = null;
  ds.obj = { kind, original: '', sql, base: null, strip: false, info: null, tab: 'def', ro: false };
  dsRenderTables();
  dsRenderObj();
}

function dsRenderObj() {
  const o = ds.obj, isNew = !o.original;
  const i = o.info;
  const ro = !!o.ro;
  $('ds-editor').innerHTML = `
    <div class="card">
      <div class="ds-toolbar">
        <span class="badge acc">${KIND_LABEL[o.kind].toUpperCase()}</span>
        <b class="mono">${esc(o.original || 'baru')}</b>
        ${isNew ? '<span class="badge ok">BARU</span>' : ''}
        ${ro ? '<span class="badge">HANYA BACA</span>' : ''}
        <span class="dirty-dot" id="ds-dirty"></span>
        <span class="spacer"></span>
        ${ro ? '' : `<label class="check small" title="Hapus klausa DEFINER=… sehingga objek dimiliki user koneksi Anda. Centang bila muncul error hak akses (SUPER/SET USER)."><input type="checkbox" id="obj-strip" ${o.strip ? 'checked' : ''}> Hapus DEFINER</label>`}
        ${isNew ? '' : `<button class="btn ghost" id="obj-query" title="Buka pemanggilan objek ini di SQL Query">⌨ Query</button>${ro ? '' : '<button class="btn danger ghost" id="obj-drop">Hapus</button>'}`}
        ${ro ? '' : `<button class="btn primary" id="obj-save">${isNew ? 'Buat' : 'Simpan'} <kbd>⌘S</kbd></button>`}
      </div>
      ${i ? `<div class="obj-meta">${i.detail ? `<span>${esc(i.detail)}</span>` : ''}${i.definer ? `<span>DEFINER ${esc(i.definer)}</span>` : ''}${i.modified ? `<span>Diubah ${esc(i.modified)}</span>` : ''}${i.comment ? `<span>${esc(i.comment)}</span>` : ''}</div>` : ''}
      ${!isNew ? `<div class="tabs"><button class="tab ${o.tab === 'def' ? 'active' : ''}" data-otab="def">Definisi</button>${o.kind === 'VIEW'
        ? `<button class="tab ${o.tab === 'data' ? 'active' : ''}" data-otab="data">Data</button>`
        : `<button class="tab ${o.tab === 'run' ? 'active' : ''}" data-otab="run" id="obj-tab-run">▶ Jalankan</button>`}</div>` : ''}
      <div id="obj-body"></div>
      <div id="obj-msg"></div>
      ${o.tab === 'def' && !ro ? `<p class="hint" style="margin-top:8px">Tulis definisi lengkap <code>CREATE ${o.kind} …</code> — tanpa DELIMITER. Disimpan dengan <code>CREATE OR REPLACE</code>: bila definisi salah, objek lama tetap utuh.</p>` : ''}
    </div>`;
  $$('[data-otab]', $('ds-editor')).forEach((b) => b.onclick = () => { o.tab = b.dataset.otab; dsRenderObj(); });
  if (!ro) {
    $('obj-strip').onchange = (e) => { o.strip = e.target.checked; };
    $('obj-save').onclick = () => dsObjSave();
  }
  if (!isNew) {
    if (!ro) $('obj-drop').onclick = () => dsObjDrop().catch(fail);
    $('obj-query').onclick = () => {
      const qn = qidFor(o.original, ds.conn);
      const call = { VIEW: `SELECT *\nFROM ${qn}\nLIMIT 100;`, FUNCTION: `SELECT ${qn}(/* argumen */);`, PROCEDURE: `CALL ${qn}(/* argumen */);` }[o.kind];
      qOpenWith(ds.conn, ds.db, call).catch(fail);
    };
  }
  if (o.tab === 'data') { dataView('obj-body', o.original, () => ds.obj === o && o.tab === 'data', () => dsRenderObj()); }
  else if (o.tab === 'run') { rtRender(o).catch((e) => { if ($('obj-body')) $('obj-body').innerHTML = `<div class="callout err">${esc(e)}</div>`; }); }
  else if (ro) {
    $('obj-body').innerHTML = `<div class="pre-wrap"><pre id="obj-ro-ddl">${esc(o.sql)}</pre><button class="btn small copy" id="obj-ro-copy">Salin</button></div>`;
    $('obj-ro-copy')?.addEventListener('click', () => copyText($('obj-ro-ddl').textContent, 'SQL disalin.'));
  } else {
    const ed = sqlEditor($('obj-body'), { value: o.sql, height: 420, onChange: (v) => { o.sql = v; dsDirty(); }, onSave: () => dsObjSave(), complete: (cx) => sqlComplete(ds.conn, ds.db, cx) });
    if (isNew) setTimeout(() => ed.focus(), 30);
  }
  dsDirty();
}

async function dsObjSave() {
  const o = ds.obj;
  if (!o) return;
  if (o.original && !isDirty() && !o.strip) return toast('Tidak ada perubahan untuk disimpan.');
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
    $('obj-msg').innerHTML = `<div class="callout err" style="white-space:pre-wrap"><b>Tidak disimpan.</b> ${esc(e)}${/DEFINER|SUPER|SET USER|denied/i.test(String(e)) ? '\n\nTips: centang "Hapus DEFINER" lalu simpan lagi.' : ''}</div>`;
  } finally { if (btn.isConnected) { btn.disabled = false; btn.classList.remove('busy'); } }
}

/* ---------- Jalankan & pratinjau function / procedure ---------- */
const RT_SESSION = 'rt-' + Math.random().toString(36).slice(2);

/* Tabel hasil hanya-baca (dipakai runner routine). */
function roTable(columns, rows) {
  const num = numericCols(columns, rows);
  return `<div class="table-wrap data"><table class="data-table">
    <thead><tr><th class="rn">#</th>${columns.map((c, i) => `<th class="${num[i] ? 'num' : ''}">${esc(c)}</th>`).join('')}</tr></thead>
    <tbody>${rows.map((r, i) => `<tr><td class="rn">${i + 1}</td>${r.map((v, c) => dataCell(v, num[c])).join('')}</tr>`).join('') || `<tr><td colspan="${columns.length + 1}" class="muted">0 baris.</td></tr>`}</tbody>
  </table></div>`;
}

async function rtRender(o) {
  const body = $('obj-body');
  if (!o.params) {
    body.innerHTML = '<div class="muted">Memuat parameter…</div>';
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
      <td>${out ? '<span class="muted small">(keluaran — ditampilkan setelah dijalankan)</span>'
        : `<input type="text" class="mono" data-rt-arg="${i}" value="${esc(a.v)}" ${a.isNull ? 'disabled' : ''} placeholder="nilai" style="width:100%">`}</td>
      <td>${out ? '' : `<label class="check small"><input type="checkbox" data-rt-null="${i}" ${a.isNull ? 'checked' : ''}> NULL</label>`}</td>
    </tr>`;
  }).join('');
  body.innerHTML = `
    ${isDirty() ? '<div class="callout warn">Definisi diubah tetapi belum disimpan — yang dijalankan adalah versi yang tersimpan di server.</div>' : ''}
    ${o.params.length ? `<div class="table-wrap"><table>
      <thead><tr><th>Mode</th><th>Parameter</th><th>Tipe</th><th>Nilai</th><th></th></tr></thead>
      <tbody>${inputs}</tbody></table></div>
      <p class="hint">Nilai dikirim sebagai literal (teks/angka/tanggal seperti <code>2024-01-31</code>), bukan ekspresi SQL.</p>`
      : `<p class="muted">${esc(KIND_LABEL[o.kind])} ini tidak memiliki parameter.</p>`}
    <div class="data-bar">
      <label class="inline-label small">Mode
        <select id="rt-mode" class="slim-select">
          <option value="read" ${o.rtMode === 'read' ? 'selected' : ''}>🔒 Baca saja (aman, di-ROLLBACK)</option>
          <option value="auto" ${o.rtMode === 'auto' ? 'selected' : ''}>⚡ Auto-commit (perubahan permanen)</option>
        </select></label>
      <label class="inline-label small muted">maks baris
        <select id="rt-max" class="slim-select">${[100, 1000, 5000].map((n) => `<option ${n === (o.rtMax || 1000) ? 'selected' : ''}>${n}</option>`).join('')}</select></label>
      <span class="spacer"></span>
      <button class="btn small ghost" id="rt-cancel" hidden>■ Hentikan</button>
      <button class="btn primary" id="rt-run">▶ Jalankan <kbd>⌘↵</kbd></button>
    </div>
    <div id="rt-out"></div>`;
  $$('[data-rt-arg]', body).forEach((el) => el.oninput = () => { o.args[el.dataset.rtArg].v = el.value; });
  $$('[data-rt-null]', body).forEach((el) => el.onchange = () => { o.args[el.dataset.rtNull].isNull = el.checked; rtRender(o); });
  $('rt-mode').onchange = (e) => { o.rtMode = e.target.value; };
  $('rt-max').onchange = (e) => { o.rtMax = Number(e.target.value); };
  $('rt-run').onclick = () => rtRun(o);
  $('rt-cancel').onclick = () => { T.core.invoke('query_cancel', { session: RT_SESSION }); toast('Menghentikan di server…'); };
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
        title: `Jalankan ${KIND_LABEL[o.kind].toLowerCase()} ${o.original} dengan auto-commit?`, wide: true,
        body: `<div class="callout err">⚡ Mode <b>Auto-commit</b>: semua perubahan yang dilakukan routine ini <b>langsung permanen</b> dan tidak bisa dibatalkan.</div><pre>${esc(r.sql)}</pre>`,
        ack: 'Saya sudah memeriksa routine ini dan memahami akibatnya.', yes: 'Jalankan', danger: true,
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
  if (!x.error && !sets.length) meta.push(`<span><b>${fmt(x.affected)}</b> baris terpengaruh</span>`);
  if (x.warnings) meta.push(`<span class="badge warn">${x.warnings} warning</span>`);
  if (x.sets_omitted) meta.push(`<span class="badge warn">${x.sets_omitted} result set lain tidak ditampilkan</span>`);
  box.innerHTML = `
    <div class="res-sql" title="${esc(r.sql)}">${esc(r.sql)}</div>
    <div class="res-meta">${x.error ? '<span class="badge err">error</span>' : '<span class="badge ok">berhasil</span>'} ${meta.join(' · ')}
      <span class="spacer"></span>
      <button class="btn small" id="rt-copy-sql">Salin SQL</button>
      <button class="btn small" id="rt-open-query" title="Buka pemanggilan ini di SQL Query">⌨ Buka di SQL Query</button>
      ${cur ? '<button class="btn small" id="rt-copy">Salin hasil</button>' : ''}</div>
    ${x.error ? `<div class="callout err" style="white-space:pre-wrap">${esc(x.error)}</div>` : ''}
    ${r.outs.length ? `<div class="small" style="margin:10px 0 4px"><b>Parameter keluaran</b></div>${roTable(r.outs.map(([n]) => n), [r.outs.map(([, v]) => v)])}` : ''}
    ${sets.length > 1 ? `<div class="tabs res-tabs">${sets.map((s, i) => `<button class="tab ${i === out.set ? 'active' : ''}" data-rtset="${i}">Result ${i + 1}<span class="cnt">${fmt(s.total_rows)}</span></button>`).join('')}</div>` : ''}
    ${cur ? `<div class="res-meta small"><span><b>${fmt(cur.total_rows)}</b> baris${cur.truncated ? ` <span class="badge warn">ditampilkan ${fmt(cur.rows.length)} pertama</span>` : ''}</span></div>${roTable(cur.columns, cur.rows)}` : ''}
    ${!x.error && !sets.length && !r.outs.length ? '<div class="muted">Selesai — routine tidak mengembalikan data.</div>' : ''}`;
  $$('[data-rtset]', box).forEach((b) => b.onclick = () => { out.set = Number(b.dataset.rtset); rtPaintOut(o); });
  $('rt-copy-sql').onclick = () => navigator.clipboard.writeText(r.sql).then(() => toast('SQL disalin.'), () => fail('Gagal menyalin.'));
  $('rt-open-query').onclick = () => qOpenWith(ds.conn, ds.db, r.sql).catch(fail);
  $('rt-copy')?.addEventListener('click', () => {
    const clean = (v) => (v == null ? 'NULL' : String(v).replace(/[\t\n\r]/g, ' '));
    const tsv = [cur.columns.join('\t'), ...cur.rows.map((row) => row.map(clean).join('\t'))].join('\n');
    navigator.clipboard.writeText(tsv).then(() => toast(`${fmt(cur.rows.length)} baris disalin.`), () => fail('Gagal menyalin.'));
  });
}

async function dsObjDrop() {
  const o = ds.obj;
  const ok = await dialog({
    title: `Hapus ${KIND_LABEL[o.kind].toLowerCase()} ${o.original}?`,
    body: `<div class="callout err">⚠ ${KIND_LABEL[o.kind]} <b>${esc(ds.db)}.${esc(o.original)}</b> akan dihapus permanen. Aplikasi/view/routine lain yang memakainya akan error.</div>`,
    typeWord: o.original, yes: 'Hapus', danger: true,
  });
  if (!ok) return;
  await api('object_drop', { connId: ds.conn, dbName: ds.db, kind: o.kind, name: o.original, confirm: o.original });
  toast(`${KIND_LABEL[o.kind]} ${o.original} dihapus.`, 'ok');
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
const Q_STARTER = '-- Tulis query di sini, lalu tekan ⌘↵\nSELECT 1;';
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
  if (t.running) return fail(`Query di tab "${qTabLabel(t)}" masih berjalan — klik Batalkan dulu.`);
  const msgs = [];
  if (t.inTx) msgs.push('⚠ <b>Transaksi terbuka</b> akan di-<b>ROLLBACK</b> — perubahan yang belum di-commit dibatalkan.');
  if (qDirty(t) && t.editor.value.trim()) msgs.push(t.id ? `Perubahan pada <b>${esc(t.name)}</b> belum disimpan.` : 'Query di tab ini belum disimpan.');
  if (gridPending(t)) msgs.push(`${gridRowsChanged(t)} baris yang diubah di grid belum disimpan.`);
  if (msgs.length && !(await dialog({ title: `Tutup tab "${qTabLabel(t)}"?`, body: msgs.map((m) => `<p>${m}</p>`).join(''), yes: 'Tutup tab', no: 'Batal', danger: true }))) return;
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
    const st = t.running ? '<span class="dot run" title="Sedang berjalan"></span>' : t.inTx ? '<span class="dot warn" title="Transaksi terbuka"></span>' : '';
    return `<div class="q-tab ${t === qs ? 'active' : ''}" role="tab" data-qtab="${t.key}" title="${esc(qTabLabel(t) + (where ? '\n' + where : ''))}">
      ${st}<span class="lbl">${esc(qTabLabel(t))}</span>${t.id && qDirty(t) ? '<span class="q-tab-dirty">●</span>' : ''}
      <button class="q-tab-x" data-qclose="${t.key}" title="Tutup tab">×</button></div>`;
  }).join('') + '<button class="q-tab-add" id="q-tab-add" title="Tab baru (⌘T)">＋</button>';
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
    title: 'Ganti nama tab',
    body: `<label>Nama tab<input id="qr-name" value="${esc(t.name || t.label)}" placeholder="Query ${t.num}" maxlength="80"></label>
      <p class="hint">${t.id ? 'Query ini sudah tersimpan — nama di daftar "Tersimpan" ikut berubah.' : 'Kosongkan untuk kembali ke nama otomatis. Klik Simpan agar query bisa dimuat lagi nanti.'}</p>`,
    yes: 'Simpan nama',
  });
  if (!ok || !qg.tabs.includes(t)) return;
  const name = $('qr-name').value.trim();
  if (t.id) {
    if (!name) return fail('Nama query tersimpan tidak boleh kosong.');
    const cur = (await api('query_saved_list')).find((q) => q.id === t.id);
    if (!cur) return fail('Query tersimpan tidak ditemukan.');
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
  $('q-title').textContent = qs.name || (qs.label ? `${qs.label} (belum disimpan)` : 'Query baru (belum disimpan)');
  $('q-dirty').textContent = qs.id && qDirty() ? '● belum disimpan' : '';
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
  setOptions(d, `<option value="">${eng === 'postgres' ? 'Pilih schema…' : 'Pilih database…'}</option>` + dbs.map((x) => `<option>${esc(x)}</option>`).join(''), t.db || fallbackDb);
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
$('q-cancel').onclick = () => { T.core.invoke('query_cancel', { session: qs.session }); toast('Menghentikan query di server…'); };
$('q-commit').onclick = (e) => { const t = qs; busy(e.currentTarget, async () => { await api('query_finish', { session: t.session, commit: true }); qSetTx(t, false); toast('Transaksi di-COMMIT — perubahan permanen.', 'ok'); }); };
$('q-rollback').onclick = (e) => { const t = qs; busy(e.currentTarget, async () => {
  const warn = await api('query_finish', { session: t.session, commit: false });
  qSetTx(t, false);
  if (warn) { await dialog({ title: 'Rollback tidak sepenuhnya berhasil', body: `<div class="callout err">⚠ ${esc(warn)}</div>`, yes: 'Mengerti', hideNo: true }); }
  else toast('Transaksi di-ROLLBACK — semua perubahan dibatalkan.', 'ok');
}); };

const KIND_BADGE = { read: ['BACA', 'ok'], use: ['USE', ''], write: ['UBAH DATA', 'warn'], ddl: ['STRUKTUR', 'err'], tx: ['TRANSAKSI', 'info'], other: ['LAINNYA', 'warn'] };
const kindBadge = (k) => { const [l, c] = KIND_BADGE[k] || [k, '']; return `<span class="badge ${c}">${l}</span>`; };

async function qConfirm(r, mode) {
  const risky = r.plan.some(([, c]) => c.risk);
  const ddlInTx = mode === 'tx' && r.plan.some(([, c]) => c.kind === 'ddl');
  const writes = r.plan.filter(([, c]) => c.kind !== 'read' && c.kind !== 'use').length;
  return dialog({
    title: `Jalankan ${r.plan.length} statement?`,
    wide: true,
    body: `
      <div class="callout ${mode === 'auto' ? 'err' : 'warn'}">${mode === 'tx'
        ? `↩ Mode <b>Transaksi</b>: ${writes} perubahan ditahan sampai Anda klik <b>Commit</b>; bisa dibatalkan dengan <b>Rollback</b>.${ddlInTx ? '<br><b>Perhatian:</b> statement STRUKTUR (CREATE/ALTER/DROP) otomatis meng-commit transaksi dan tidak bisa di-rollback.' : ''}`
        : `⚡ Mode <b>Auto-commit</b>: ${writes} perubahan <b>langsung permanen</b> dan tidak bisa dibatalkan.`}</div>
      <div class="table-wrap" style="max-height:340px"><table>
        <thead><tr><th>#</th><th>Jenis</th><th>Statement</th></tr></thead>
        <tbody>${r.plan.map(([sql, c], i) => `<tr><td class="rn">${i + 1}</td><td>${kindBadge(c.kind)}</td><td><div class="mono">${esc(sql)}</div>${c.risk ? `<div class="danger-text small">⛔ ${esc(c.risk)}</div>` : ''}</td></tr>`).join('')}</tbody>
      </table></div>`,
    ack: risky || ddlInTx || mode === 'auto' ? 'Saya sudah memeriksa statement di atas dan memahami akibatnya.' : null,
    yes: mode === 'tx' ? 'Jalankan dalam transaksi' : 'Jalankan',
    danger: risky || mode === 'auto',
  });
}

async function qRun(all) {
  const t = qs;
  if (!t || t.running) return;
  if (!(await gridConfirmDiscard(t))) return;
  if (t === qs) { t.conn = $('q-conn').value; t.db = $('q-db').value; t.mode = $('q-mode').value; t.max = $('q-max').value; }
  if (!t.conn) return fail('Pilih koneksi dulu.');
  const sel = all ? '' : t.editor.selection();
  const sql = (sel.trim() ? sel : t.editor.value).trim();
  if (!sql) return fail('Editor masih kosong.');
  const spec = { session: t.session, conn_id: t.conn, db: t.db || '', sql, mode: t.mode, max_rows: Number(t.max) || 1000, confirmed: false };
  qSetRunning(t, true);
  qSetOut(t, { html: '<div class="card muted">Menjalankan…</div>' });
  try {
    let r = await api('query_run', { spec });
    if (r.needs_confirm) {
      qSetRunning(t, false);
      if (t !== qs) qActivate(t);   // konfirmasi selalu ditampilkan bersama tab-nya
      if (!(await qConfirm(r, spec.mode))) { qSetOut(t, { html: '<div class="card muted">Dibatalkan — tidak ada yang dijalankan.</div>' }); return; }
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
      ${qs.mode === 'read' ? '<button class="btn small" id="q-to-tx">Ganti ke mode Transaksi</button>' : ''}</div>`;
    $('q-to-tx')?.addEventListener('click', () => { $('q-mode').value = 'tx'; $('q-mode').dispatchEvent(new Event('change')); toast('Mode Transaksi aktif — jalankan lagi.'); });
  } else qPaintResults(o.r, o.selection);
}

function qRenderResults(t, r, selection) {
  if (r.blocked) { qSetOut(t, { blocked: r.blocked }); return; }
  // CALL dengan beberapa result set: tiap result set tambahan jadi tab sendiri (hanya baca).
  const flat = [];
  for (const x of r.results) {
    flat.push(x.extra_sets?.length ? { ...x, set_no: 1 } : x);
    (x.extra_sets || []).forEach((s, k) => flat.push({
      ...x, ...s, set_no: k + 2, extra_sets: [], edit: null, locked_cells: [], affected: 0, last_insert_id: null, warnings: 0, info: '',
      edit_reason: 'Hanya baca: result set tambahan dari CALL',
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
        <b>${r.results.filter((x) => (x.set_no || 1) === 1).length} statement ${selection ? '(teks terpilih)' : ''}</b> · ${dur(r.total_ms)}
        ${errs ? `<span class="badge err">${errs} error</span>` : '<span class="badge ok">berhasil</span>'}
        ${r.not_run ? `<span class="badge warn">${r.not_run} statement berikutnya tidak dijalankan</span>` : ''}
        ${r.in_tx ? '<span class="badge warn">transaksi terbuka</span>' : ''}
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
  const g = t.grid;
  return g ? new Set([...Object.keys(g.edits).filter((r) => Object.keys(g.edits[r]).length), ...g.del]).size + g.added.length : 0;
};
async function gridConfirmDiscard(t = qs) {
  if (!gridPending(t)) return true;
  if (t !== qs) qActivate(t);
  return dialog({ title: 'Buang perubahan data?', body: `<p>Ada ${gridRowsChanged(t)} baris yang diubah di grid dan belum disimpan.</p>`, yes: 'Buang perubahan', no: 'Kembali', danger: true });
}
const newGrid = (idx) => ({ idx, editing: false, edits: {}, del: new Set(), added: [] });

function qRenderPanel() {
  const x = qs.results[qs.resTab];
  if (!x) return;
  if (!qs.grid || qs.grid.idx !== qs.resTab) qs.grid = newGrid(qs.resTab);
  const g = qs.grid, e = x.edit, editing = !!(e && g.editing);
  const locked = new Set((x.locked_cells || []).map(([r, c]) => r + ':' + c));
  const meta = [kindBadge(x.kind), `<span>${dur(x.ms)}</span>`];
  const off = x.offset || 0, pageable = x.kind === 'read' && !x.set_no && !x.error && (off > 0 || x.truncated);
  if (x.columns.length) meta.push(`<span><b>${fmt(x.total_rows)}</b> baris${off || x.truncated ? ` <span class="badge warn">ditampilkan ${fmt(off + (x.rows.length ? 1 : 0))}–${fmt(off + x.rows.length)}</span>` : ''}</span>`);
  else if (!x.error) meta.push(`<span><b>${fmt(x.affected)}</b> baris terpengaruh</span>`);
  if (x.last_insert_id) meta.push(`<span>ID terakhir: <b>${x.last_insert_id}</b></span>`);
  if (x.warnings) meta.push(`<span class="badge warn">${x.warnings} warning</span>`);
  if (x.info) meta.push(`<span class="muted">${esc(x.info)}</span>`);
  if (x.sets_omitted) meta.push(`<span class="badge warn">${x.sets_omitted} result set lain tidak ditampilkan</span>`);

  let bar = '';
  if (x.columns.length) {
    if (pageable) bar += `<button class="btn small" id="q-prev" ${off > 0 ? '' : 'disabled'} title="Halaman sebelumnya">‹ Sebelumnya</button><button class="btn small" id="q-next" ${x.truncated ? '' : 'disabled'} title="Halaman berikutnya">Berikutnya ›</button><span class="hint">${fmt(x.rows.length)} baris per halaman (atur lewat "Maks. baris tampil")</span>`;
    if (!e) bar += `<span class="hint" title="${esc(x.edit_reason || '')}">🔒 ${esc((x.edit_reason || 'Hanya baca').replace(/^Hanya baca: /, 'Hanya baca — '))}</span>`;
    else if (!editing) bar += `<button class="btn small" id="g-edit">✎ Edit data</button><span class="hint">tabel <code>${esc(e.schema)}.${esc(e.table)}</code> · kunci <code>${esc(e.key.join(', '))}</code>${e.engine && !['InnoDB', 'PostgreSQL', 'SQLite'].includes(e.engine) ? ` · <span class="danger-text">${esc(e.engine)} non-transaksional</span>` : ''}</span>`;
    else {
      const n = gridRowsChanged();
      bar += `<span class="badge acc">✎ MODE EDIT · ${esc(e.table)}</span>
        <button class="btn small" id="g-add">+ Baris</button>
        <span class="spacer"></span>
        <span class="small ${n ? '' : 'muted'}">${n ? `${n} baris berubah` : 'Klik dua kali sel untuk mengedit'}</span>
        <button class="btn small ghost" id="g-revert" ${n ? '' : 'disabled'}>Batalkan perubahan</button>
        <button class="btn small go" id="g-save" ${n ? '' : 'disabled'}>Simpan perubahan</button>
        <button class="btn small" id="g-done">Selesai</button>`;
    }
  }
  const num = numericCols(x.columns, x.rows);
  const cellHtml = (v, cls, attrs, c) => dataCell(v, c != null && num[c], cls, attrs);
  const colEditable = (c) => editing && e.columns[c]?.editable;
  const head = x.columns.map((c, i) => {
    const ki = e ? (e.key_idx.includes(i) ? '<span class="ki" title="Kolom kunci">🔑</span>' : !e.columns[i]?.editable ? `<span class="ki" title="${esc(e.columns[i]?.reason || '')}">🔒</span>` : '') : '';
    return `<th class="${num[i] ? 'num' : ''}">${esc(c)}${editing ? ki : ''}</th>`;
  }).join('');
  const body = x.rows.map((row, r) => {
    const del = editing && g.del.has(r);
    const tds = row.map((v, c) => {
      const ed = g.edits[r] && Object.prototype.hasOwnProperty.call(g.edits[r], c);
      const val = ed ? g.edits[r][c] : v;
      const can = colEditable(c) && !locked.has(r + ':' + c) && !del;
      return cellHtml(val, `${can ? 'ce' : editing ? 'lk' : ''} ${ed ? 'chg' : ''}`, `data-qr="${r}" data-qc="${c}"${can ? ` tabindex="0" data-r="${r}" data-c="${c}"` : ''}`, c);
    }).join('');
    const act = editing ? `<td class="act"><button class="btn icon ghost" data-gdel="${r}" title="${del ? 'Batal hapus' : 'Tandai hapus'}">${del ? '↺' : '🗑'}</button></td>` : '';
    return `<tr class="${del ? 'rdel' : ''}">${act}<td class="rn">${off + r + 1}</td>${tds}</tr>`;
  }).join('');
  const added = editing ? g.added.map((nr, i) => `<tr class="radd"><td class="act"><button class="btn icon ghost" data-gaddrm="${i}" title="Hapus baris baru">✕</button></td><td class="rn">+</td>${x.columns.map((_, c) => {
    const can = e.columns[c]?.editable;
    const has = Object.prototype.hasOwnProperty.call(nr, c);
    if (!can) return `<td class="lk muted small" data-qn="${i}" data-qc="${c}">${e.columns[c]?.auto_increment ? 'otomatis' : '—'}</td>`;
    return has ? cellHtml(nr[c], 'ce chg', `tabindex="0" data-qn="${i}" data-qc="${c}" data-n="${i}" data-c="${c}"`, c) : `<td class="ce muted small" tabindex="0" data-qn="${i}" data-qc="${c}" data-n="${i}" data-c="${c}">${e.columns[c].auto_increment ? 'otomatis' : e.columns[c].has_default ? 'DEFAULT' : '⚠ wajib'}</td>`;
  }).join('')}</tr>`).join('') : '';

  $('q-res-panel').innerHTML = `
    <div class="res-sql" title="${esc(x.sql)}">${esc(x.sql)}</div>
    <div class="res-meta">${meta.join(' · ')}${x.columns.length ? `<span class="spacer"></span><span class="hint small">${esc(tt(editing ? 'val.inspect_edit_hint' : 'val.inspect_hint', null, ''))}</span><button class="btn small" id="q-copy">Salin hasil</button><button class="btn small" id="q-exp-csv">CSV</button><button class="btn small" id="q-exp-xlsx">Excel</button>` : ''}</div>
    ${x.error ? `<div class="callout err" style="white-space:pre-wrap">${esc(x.error)}</div>` : ''}
    ${bar ? `<div class="grid-bar">${bar}</div>` : ''}
    ${x.columns.length ? `<div class="table-wrap data"><table class="datagrid data-table ${editing ? 'editing-grid' : ''}">
      <thead><tr>${editing ? '<th></th>' : ''}<th class="rn">#</th>${head}</tr></thead>
      <tbody id="g-body">${body}${added}${!x.rows.length && !g.added.length ? `<tr><td colspan="${x.columns.length + 2}" class="muted">0 baris.</td></tr>` : ''}</tbody>
    </table></div>` : ''}`;

  attachColResize($('q-res-panel').querySelector('table.data-table'));
  $('q-prev')?.addEventListener('click', () => qPage(-1).catch(fail));
  $('q-next')?.addEventListener('click', () => qPage(1).catch(fail));
  $('q-copy')?.addEventListener('click', () => {
    const clean = (v) => (v == null ? 'NULL' : String(v).replace(/[\t\n\r]/g, ' '));
    const tsv = [x.columns.join('\t'), ...x.rows.map((r) => r.map(clean).join('\t'))].join('\n');
    navigator.clipboard.writeText(tsv).then(() => toast(`${fmt(x.rows.length)} baris disalin — bisa ditempel ke Excel/Numbers.`), () => fail('Gagal menyalin.'));
  });
  $('q-exp-csv')?.addEventListener('click', () => safe(() => exportRowsViaDialog('csv', x.columns, x.rows, 'hasil_query'))());
  $('q-exp-xlsx')?.addEventListener('click', () => safe(() => exportRowsViaDialog('xlsx', x.columns, x.rows, 'hasil_query'))());
  $('g-edit')?.addEventListener('click', () => {
    if (qs.inTx) return fail('Selesaikan transaksi terbuka (Commit/Rollback) dulu sebelum mengedit data di grid.');
    g.editing = true; qRenderPanel();
    toast('Mode edit aktif. Klik dua kali sel untuk mengubah; perubahan baru tersimpan setelah "Simpan perubahan".');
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
  if (!n || n.error) return fail(n?.error || r.blocked || 'Gagal memuat halaman.');
  t.results[idx] = { ...n, index: x.index };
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
  if (val === null && !col.nullable) { fail(`Kolom ${col.name} tidak boleh NULL.`); return false; }
  let key;
  if (td.dataset.n != null) { const n = Number(td.dataset.n); g.added[n][c] = val; key = `[data-n="${n}"][data-c="${c}"]`; }
  else {
    const r = Number(td.dataset.r);
    g.edits[r] = g.edits[r] || {};
    if (val === x.rows[r][c]) delete g.edits[r][c]; else g.edits[r][c] = val;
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
  inp.title = `${col.name} · ${col.data_type}${col.nullable ? '' : ' · NOT NULL'}${multi ? ' · ⌘↵ simpan' : ''}`;
  inp.focus();
  inp.select();
  let done = false;
  const commit = (next) => { if (done) return; done = true; gridSet(td, inp.value, next); };
  const cancel = () => { if (done) return; done = true; qRenderPanel(); document.querySelector(`#g-body td[data-c="${c}"]${td.dataset.n != null ? `[data-n="${td.dataset.n}"]` : `[data-r="${td.dataset.r}"]`}`)?.focus(); };
  inp.addEventListener('keydown', (ev) => {
    ev.stopPropagation();
    if (ev.key === 'Escape') { ev.preventDefault(); cancel(); }
    else if (ev.key === 'Tab') { ev.preventDefault(); commit(true); }
    else if (ev.key === 'Enter' && (!multi || ev.metaKey)) { ev.preventDefault(); commit(false); }
  });
  inp.addEventListener('blur', () => setTimeout(() => { if (!done && !td.contains(document.activeElement)) commit(false); }, 120));
  td.querySelector('[data-null]')?.addEventListener('mousedown', (ev) => { ev.preventDefault(); done = true; gridSet(td, null); });
}

async function gridSave() {
  const t = qs, idx = t.resTab, x = t.results[idx], g = t.grid, e = x.edit;
  if (t.inTx) return fail('Selesaikan transaksi terbuka (Commit/Rollback) dulu.');
  const name = (c) => e.columns[c].name;
  const keyOf = (r) => e.key_idx.map((i) => x.rows[r][i]);
  const changes = [];
  for (const [r, cols] of Object.entries(g.edits)) {
    const ri = Number(r);
    if (g.del.has(ri) || !Object.keys(cols).length) continue;
    changes.push({ op: 'update', key: keyOf(ri), set: Object.entries(cols).map(([c, v]) => [name(c), v]), orig: Object.keys(cols).map((c) => [name(c), x.rows[ri][c]]) });
  }
  for (const nr of g.added) {
    const missing = e.columns.filter((c, i) => c.editable && !c.has_default && !Object.prototype.hasOwnProperty.call(nr, i)).map((c) => c.name);
    if (missing.length) return fail(`Baris baru: kolom wajib belum diisi — ${missing.join(', ')}.`);
    changes.push({ op: 'insert', set: Object.entries(nr).map(([c, v]) => [name(c), v]) });
  }
  for (const r of g.del) changes.push({ op: 'delete', key: keyOf(r) });
  if (!changes.length) return toast('Tidak ada perubahan.');
  const spec = { conn_id: t.conn, schema: e.schema, table: e.table, key: e.key, changes, confirmed: false };
  const plan = await api('grid_apply', { spec });
  const risky = g.del.size > 0 || (e.engine && !['InnoDB', 'PostgreSQL', 'SQLite'].includes(e.engine));
  const ok = await dialog({
    title: `Simpan ${changes.length} perubahan ke ${e.table}?`,
    wide: true,
    body: `<div class="issues" style="margin-bottom:10px">${plan.warnings.map((w) => `<div class="issue ${/DIHAPUS|non-transaksional/.test(w) ? 'error' : 'info'}" style="grid-template-columns:1fr"><span>${esc(w)}</span></div>`).join('')}</div>
      <p class="small muted">Dijalankan dalam satu transaksi (strict mode). Bila ada baris yang sudah diubah orang lain sejak dimuat, semua dibatalkan.</p>
      <pre>${esc(plan.statements.join(';\n') + ';')}</pre>`,
    ack: risky ? 'Saya sudah memeriksa perubahan di atas.' : null,
    yes: 'Simpan', danger: risky,
  });
  if (!ok) return;
  spec.confirmed = true;
  const btn = $('g-save');
  btn && (btn.disabled = true, btn.classList.add('busy'));
  let res;
  try { res = await api('grid_apply', { spec }); }
  catch (err) {
    await dialog({ title: 'Perubahan tidak disimpan', wide: true, hideNo: true, yes: 'Tutup', body: `<div class="callout err" style="white-space:pre-wrap">${esc(err)}</div>` });
    if (btn?.isConnected) { btn.disabled = false; btn.classList.remove('busy'); }
    return;
  }
  toast(`${res.applied} perubahan tersimpan ke ${e.table}.`, 'ok');
  // Muat ulang hasil dari server (sesi baca terpisah) agar grid menampilkan data terbaru.
  try {
    const r = await api('query_run', { spec: { session: 'grid-' + Q_SESSION, conn_id: t.conn, db: t.db || '', sql: x.full_sql, mode: 'read', max_rows: Number(t.max) || 1000, offset: x.offset || 0, confirmed: false } });
    if (r.results?.[0]) { t.results[idx] = { ...r.results[0], index: x.index }; }
  } catch (err) { fail('Data tersimpan, tetapi gagal memuat ulang: ' + err); }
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
  $('q-filter').placeholder = qg.side === 'saved' ? 'Cari query tersimpan…' : 'Cari di riwayat…';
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
        <button class="btn icon ghost act" data-qdel="${esc(x.id)}" title="Hapus">🗑</button>
      </div>`).join('') : `<div class="empty">${qg.saved.length ? 'Tidak ada yang cocok.' : 'Belum ada query tersimpan.<br>Tulis query lalu tekan <b>⌘S</b>.'}</div>`;
  } else {
    const list = qg.history.filter((x) => !qv || x.sql.toLowerCase().includes(qv));
    $('q-list').innerHTML = list.length ? list.map((x, i) => `
      <div class="item" data-hist="${qg.history.indexOf(x)}" title="${esc(x.sql.slice(0, 400))}">
        <span class="${x.ok ? 'hist-ok' : 'hist-err'}">${x.ok ? '✓' : '✕'}</span>
        <div class="grow"><div class="s sql">${esc(x.sql.replace(/\s+/g, ' ').slice(0, 70))}</div><div class="s">${esc(x.at.slice(5, 16))} · ${esc(x.mode)} · ${esc(x.summary)}</div></div>
      </div>`).join('') : '<div class="empty">Riwayat kosong.</div>';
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
  if (!t.editor.value.trim()) return fail('Editor kosong — tidak ada yang disimpan.');
  let id = asNew ? '' : t.id || '', name = t.name;
  if (!id) {
    const ok = await dialog({
      title: asNew ? 'Simpan sebagai query baru' : 'Simpan query',
      body: `<label>Nama query<input id="qs-name" value="${esc(asNew && t.name ? t.name + ' (salinan)' : t.label)}" placeholder="mis. Cek stok minus per gudang"></label>
        <p class="hint">Disimpan di Mac ini beserta koneksi &amp; database yang sedang dipilih.</p>`,
      yes: 'Simpan',
    });
    if (!ok) return;
    name = $('qs-name').value.trim();
    if (!name) return fail('Nama query wajib diisi.');
  }
  if (t === qs) { t.conn = $('q-conn').value; t.db = $('q-db').value; }
  const saved = await api('query_saved_save', { query: { id, name, sql: t.editor.value, conn_id: t.conn, db: t.db } });
  t.id = saved.id; t.name = saved.name; t.base = saved.sql;
  qOnChange(t);
  qRenderTabs();
  if (t === qs) qTitle();
  toast(`Query "${saved.name}" tersimpan.`, 'ok');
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
  if (!x || !(await dialog({ title: 'Hapus query tersimpan?', body: `<p>Query <b>${esc(x.name)}</b> dihapus dari daftar. Database tidak terpengaruh.</p>`, yes: 'Hapus', danger: true }))) return;
  await api('query_saved_delete', { id });
  for (const t of qg.tabs.filter((t) => t.id === id)) { t.id = null; t.name = ''; t.base = ''; qOnChange(t); }
  qRenderTabs();
  if (qs) qTitle();
  await qLoadSide();
}
$('q-history-clear').onclick = async () => {
  if (!(await dialog({ title: 'Hapus semua riwayat?', body: '<p>Riwayat query yang pernah dijalankan dihapus. Query tersimpan tidak terpengaruh.</p>', yes: 'Hapus riwayat', danger: true }))) return;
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
  sys.textContent = st.system === 'touchid' ? '👆 Buka dengan Touch ID' : '🔑 Buka dengan password Mac';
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
  $('lock-msg').textContent = password ? '' : 'Menunggu verifikasi macOS…';
  try { lockState = await T.core.invoke('call', { cmd: 'unlock', args: { password } }); hideLock(); }
  catch (e) { $('lock-msg').textContent = String(e); $('lock-pw').select(); }
}
$('lock-system').onclick = (e) => busy(e.currentTarget, () => tryUnlock(null));
$('lock-pw-form').addEventListener('submit', (e) => { e.preventDefault(); if ($('lock-pw').value) busy(e.submitter, () => tryUnlock($('lock-pw').value)); });

async function lockNow() {
  if (!lockState?.enabled) return toast('Aktifkan kunci aplikasi di Pengaturan dulu.');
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

const methodText = (st) => st.system === 'touchid' ? '👆 Touch ID tersedia — buka kunci dengan sidik jari (atau password Mac).'
  : st.system === 'password' ? '🔑 Touch ID belum diatur di Mac ini — buka kunci memakai password login Mac.'
  : '⚠ Autentikasi sistem tidak tersedia — atur password aplikasi untuk memakai kunci.';

function renderLtsBanner(st) {
  const srcBadge = st.source === 'bawaan'
    ? '<span class="badge">Bawaan Offline</span>'
    : `<span class="badge ok">${esc(st.source)}</span>`;
  const fetched = st.fetched_at ? ` · Diunduh ${esc(st.fetched_at.slice(0, 19).replace('T', ' '))}` : '';
  $('set-lts-status').innerHTML = `
    <div style="margin-bottom:6px">${srcBadge} Data per <b>${esc(st.data_as_of)}</b>${fetched}</div>
    <div class="muted">Rekomendasi LTS saat ini:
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
  $('set-pw-status').innerHTML = st.has_password ? '<span class="badge ok">TERPASANG</span> Password aplikasi sudah diatur.' : '<span class="badge">BELUM DIATUR</span>';
  $('set-pw').textContent = st.has_password ? 'Ganti password' : 'Atur password';
  $('set-pw-del').hidden = !st.has_password;
  $('lock-now').hidden = !st.enabled;
  $('set-dir').textContent = (await api('reports_dir')).replace(/\/reports$/, '');
  await renderLtsSettings().catch((e) => {
    if ($('set-lts-status')) $('set-lts-status').textContent = String(e);
  });
}
if ($('set-lts-refresh')) {
  $('set-lts-refresh').onclick = () => busy($('set-lts-refresh'), async () => {
    const url = $('set-lts-url').value.trim() || null;
    const st = await api('lifecycle_refresh', { url });
    renderLtsBanner(st);
    toast(`Katalog versi LTS diperbarui (${st.source}).`, 'ok');
  });
}
if ($('set-lts-reset')) {
  $('set-lts-reset').onclick = () => busy($('set-lts-reset'), async () => {
    const st = await api('lifecycle_reset');
    renderLtsBanner(st);
    toast('Katalog LTS dikembalikan ke data bawaan aplikasi.', 'ok');
  });
}
$('set-suggest').checked = ls.get('ed.suggest', true) !== false;
$('set-suggest').addEventListener('change', (e) => { ls.set('ed.suggest', e.target.checked); toast(e.target.checked ? 'Saran otomatis aktif.' : 'Saran otomatis nonaktif — buka manual dengan ⌃Space / ⌥Esc.'); });

async function askPassword(title, reasonHtml) {
  const ok = await dialog({ title, body: `${reasonHtml}<label>Password aplikasi<input type="password" id="ap-cur" autocomplete="off"></label>`, yes: 'Lanjutkan' });
  return ok ? $('ap-cur').value : undefined;
}

$('set-lock-enabled').addEventListener('change', async (e) => {
  const enabled = e.target.checked;
  let password = null;
  if (!enabled && lockState.system === 'none') {
    password = await askPassword('Nonaktifkan kunci', '<p>Masukkan password aplikasi untuk menonaktifkan kunci.</p>');
    if (password === undefined) { e.target.checked = true; return; }
  }
  try {
    lockState = await api('lock_configure', { enabled, idleMinutes: Number($('set-idle').value), password });
    toast(enabled ? 'Kunci aplikasi aktif.' : 'Kunci aplikasi dinonaktifkan.', 'ok');
  } catch (err) { fail(err); }
  renderSettings().catch(fail);
});
$('set-idle').addEventListener('change', async () => {
  try { lockState = await api('lock_configure', { enabled: lockState.enabled, idleMinutes: Number($('set-idle').value), password: null }); toast('Waktu kunci otomatis disimpan.'); }
  catch (err) { fail(err); }
  renderSettings().catch(fail);
});
$('set-pw').onclick = async () => {
  const has = lockState?.has_password;
  const ok = await dialog({
    title: has ? 'Ganti password aplikasi' : 'Atur password aplikasi',
    body: `${has ? `<label>Password saat ini <span class="hint">${lockState.system !== 'none' ? '— kosongkan untuk verifikasi dengan Touch ID / password Mac' : ''}</span><input type="password" id="ap-cur" autocomplete="off"></label>` : ''}
      <label>Password baru <span class="hint">(min. 8 karakter)</span><input type="password" id="ap-new" autocomplete="new-password"></label>
      <label>Ulangi password baru<input type="password" id="ap-new2" autocomplete="new-password"></label>`,
    yes: 'Simpan',
  });
  if (!ok) return;
  const nw = $('ap-new').value, nw2 = $('ap-new2').value, cur = has ? $('ap-cur').value : null;
  if (nw.length < 8) return fail('Password minimal 8 karakter.');
  if (nw !== nw2) return fail('Ulangan password tidak sama.');
  try { lockState = await api('lock_set_password', { newPassword: nw, current: cur || null }); toast('Password aplikasi disimpan.', 'ok'); }
  catch (err) { fail(err); }
  renderSettings().catch(fail);
};
$('set-pw-del').onclick = async () => {
  let cur = null;
  if (lockState.system === 'none') { cur = await askPassword('Hapus password aplikasi', '<p>Masukkan password aplikasi saat ini.</p>'); if (cur === undefined) return; }
  else if (!(await dialog({ title: 'Hapus password aplikasi?', body: '<p>Anda akan diminta verifikasi Touch ID / password Mac.</p>', yes: 'Hapus', danger: true }))) return;
  try { lockState = await api('lock_set_password', { newPassword: null, current: cur }); toast('Password aplikasi dihapus.', 'ok'); }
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
  if (e.metaKey && e.shiftKey && e.key.toLowerCase() === 't' && $('lock').hidden) {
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
  applyTheme(currentTheme(), { save: false });
  syncSshUi();
  tlsHint();
  renderConnList();
  fillConnSelects();
  renderEnvIndicators();
  if (ds.db) dsKindCounts();
  if (typeof renderHelpLang === 'function') renderHelpLang(lang);
  if (!$('conn-form')?.id?.value && $('conn-form-title')) $('conn-form-title').textContent = tt('conn.form_new', null, 'Koneksi Baru');
  if (currentView === 'home') renderHome().catch(() => {});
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
    body.innerHTML = lang === 'en' && window.HELP_EN_HTML ? window.HELP_EN_HTML : HELP_ID_HTML;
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
  if (!navigator.clipboard) return fail('Clipboard tidak tersedia.');
  navigator.clipboard.writeText(text).then(() => toast(msg, 'ok'), () => fail('Gagal menyalin ke clipboard.'));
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
  const mysql = isMysqlFamily(connById(ds.conn));
  const items = [
    { label: 'Buka Struktur', run: () => { ds.tab = 'cols'; return dsOpenTable(t); } },
    { label: 'Lihat Data', run: () => { ds.tab = 'data'; return dsOpenTable(t); } },
    { label: 'Lihat DDL', run: () => { ds.tab = 'ddl'; return dsOpenTable(t); } },
    { label: 'Buka di SQL Query (SELECT 100)', run: () => qOpenWith(ds.conn, ds.db, `SELECT * FROM ${qidFor(t, ds.conn)} LIMIT 100;`) },
    '-',
    { label: 'Jadikan Sumber Transfer Kustom', run: async () => { await go('transfer'); await trSelectSide('src', ds.conn, ds.db, t); await trLoadCols(); } },
    { label: 'Jadikan Tujuan Transfer Kustom', run: async () => { await go('transfer'); await trSelectSide('tgt', ds.conn, ds.db, t); await trLoadCols(); } },
    { label: 'Export CSV / Excel (.xlsx)…', run: () => tabularOpenExport(ds.conn, ds.db, t) },
    { label: 'Salin Nama Tabel', run: () => copyText(t, `Disalin: ${t}`) },
    ...(mysql ? ['-', { label: 'Hapus Tabel…', danger: true, run: () => dsDropTableNamed(t) }] : []),
  ];
  openCtxMenu(e.clientX, e.clientY, `${ds.db}.${t}`, items);
});

$('ds-dbs').addEventListener('contextmenu', (e) => {
  const it = e.target.closest('[data-db]');
  if (!it || !ds.conn) return;
  e.preventDefault();
  const db = it.dataset.db;
  const mysql = isMysqlFamily(connById(ds.conn));
  const items = [
    { label: 'Buka', run: () => dsSelectDb(db) },
    { label: 'Buka di SQL Query', run: async () => { await go('query'); await qSetConnDb(ds.conn, db); } },
    ...(mysql ? [
      { label: 'Cari di Database ini…', run: () => findOpenDb(ds.conn, db) },
      { label: 'Bandingkan Skema…', run: () => diffOpenSrc(ds.conn, db) },
      { label: 'Monitor Server…', run: () => monOpenConn(ds.conn) },
      { label: 'Export Database (.sql)…', run: () => dumpOpenDb(ds.conn, db) },
    ] : []),
    { label: 'Salin Nama', run: () => copyText(db, `Disalin: ${db}`) },
    ...(mysql ? ['-', { label: 'Hapus Database…', danger: true, run: () => dsDropDb(db) }] : []),
  ];
  openCtxMenu(e.clientX, e.clientY, db, items);
});

/* ------------------------------------------------------------- Command Palette (⌘K) */
const CMDK_VIEWS = [
  ['home', 'Beranda', 'Ringkasan alur & aktivitas', '⌘1'],
  ['conn', 'Koneksi Database', 'Kelola koneksi & cek status server', '⌘2'],
  ['designer', 'DB Designer', 'Edit struktur tabel, index, FK, & data', '⌘3'],
  ['query', 'SQL Query', 'Editor SQL multi-tab, transaksi, grid edit', '⌘4'],
  ['audit', 'Audit Upgrade', 'Cek kesiapan server sebelum upgrade', '⌘5'],
  ['clone', 'Clone Database', 'Salin penuh database ke server tujuan', '⌘6'],
  ['merge', 'Gabung Database', 'Konsolidasi multi-database dengan prefix', ''],
  ['transfer', 'Transfer Kustom', 'Pemetaan kolom, ekspresi SQL & validasi', '⌘7'],
  ['maps', 'Pemetaan Tersimpan', 'Daftar konfigurasi transfer yang disimpan', ''],
  ['pipeline', 'Batch Pipeline', 'Jalankan banyak pemetaan tersimpan berurutan', ''],
  ['dump', 'Export / Import Database', 'Cadangkan & muat file .sql / .sql.gz', ''],
  ['find', 'Cari di Database', 'Cari teks/kolom lintas tabel dalam 1 database', ''],
  ['tabular', 'Export / Import CSV & Excel', 'Ekspor & impor file .csv dan .xlsx', ''],
  ['diff', 'Bandingkan Skema', 'Structure Sync: bandingkan & sinkronkan DDL antar database', ''],
  ['monitor', 'Monitor Server', 'Lihat proses aktif (SHOW PROCESSLIST) & hentikan query lambat', ''],
  ['reports', 'Laporan', 'Riwayat hasil audit, clone & transfer', '⌘8'],
  ['settings', 'Pengaturan', 'Tema, kunci aplikasi & folder data', '⌘,'],
  ['help', 'Panduan', 'Dokumentasi & pintasan keyboard', '⌘9'],
];
let cmdkItems = [], cmdkHl = 0, cmdkPrevFocus = null;

function cmdkBuildItems(query) {
  const qv = query.toLowerCase().trim();
  const out = [];
  for (const [view, title, sub, kbd] of CMDK_VIEWS) {
    if (!qv || title.toLowerCase().includes(qv) || sub.toLowerCase().includes(qv) || view.includes(qv)) {
      out.push({ group: 'Menu', icon: `ico-${view === 'tabular' ? 'sheet' : view}`, title, sub, kbd, run: () => go(view) });
    }
  }
  if (ds.conn && ds.db) {
    const tbls = (cache.tables[ds.conn + '|' + ds.db] || []).filter((t) => t.table_type === 'BASE TABLE');
    const matched = tbls.filter((t) => !qv || t.name.toLowerCase().includes(qv)).slice(0, 60);
    for (const t of matched) {
      out.push({
        group: `Tabel di ${ds.db}`,
        icon: 'ico-table',
        title: t.name,
        sub: `${t.engine || ''} · ~${fmt(t.rows_estimate)} baris`,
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
        group: 'Pemetaan Tersimpan',
        icon: 'ico-maps',
        title: m.name,
        sub: `${m.src_table || '?'} → ${m.tgt_table || '?'} · ${fmt((m.mappings || []).length)} kolom`,
        kbd: '',
        run: async () => { await go('transfer'); await trOpenSaved(m.id); },
      });
    }
  }
  for (const p of pl.list) {
    const hay = `${p.name} ${p.description || ''}`;
    if (!qv || hay.toLowerCase().includes(qv)) {
      out.push({
        group: 'Batch Pipeline',
        icon: 'ico-pipeline',
        title: p.name,
        sub: `${fmt((p.steps || []).filter((s) => s.enabled).length)} langkah aktif`,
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
    list.innerHTML = '<div class="empty">Tidak ada item yang cocok.</div>';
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
  if (!c || !d) { box.innerHTML = '<div class="muted small pad">Pilih database dulu.</div>'; return; }
  box.innerHTML = '<div class="muted small pad">Memuat tabel…</div>';
  const tbls = (await getTables(c, d)).filter((t) => t.table_type === 'BASE TABLE');
  checklist(box, tbls.map((t) => ({ value: t.name, label: t.name, hint: fmt(t.rows_estimate) })), { placeholder: 'Cari nama tabel…' });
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
  if (!conn_id || !db_name) throw 'Pilih koneksi dan database terlebih dahulu.';
  if (!query) throw 'Masukkan kata kunci pencarian.';
  const req = {
    conn_id, db_name, query,
    scope: $('find-scope').value,
    tables: $('find-tables')._cl?.values() || [],
    case_sensitive: $('find-case').checked,
    exact: $('find-exact').checked,
    max_per_table: 20, max_total: 200,
  };
  showProgress('Mencari di database…', `${db_name} · "${query}"`);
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
    <td class="act">${h.table && (h.kind === 'TABLE' || h.kind === 'COLUMN') ? `<button class="btn small" type="button" data-fschema="${esc(h.table)}">Buka Tabel →</button>` : ''}</td>
  </tr>`).join('');
  const dataRows = r.data_hits.map((h, i) => `<tr>
    <td class="mono">${esc(h.table)}</td>
    <td><div class="find-hit-cols">${h.matched_cols.map((c) => `<span class="badge acc">${esc(c)}</span>`).join('')}</div></td>
    <td class="small mono">${esc(h.preview)}</td>
    <td class="act"><button class="btn small" type="button" data-fdata="${i}">Lihat Data →</button></td>
  </tr>`).join('');
  $('find-result').innerHTML = `
    <div class="card">
      <div class="verdict ${r.cancelled ? 'warn' : total ? 'ok' : 'warn'}">
        <div class="big">${r.cancelled ? 'Pencarian dibatalkan' : `${fmt(total)} temuan di ${esc(r.db_name)}`}</div>
        <div class="detail">${fmt(r.schema_hits.length)} skema · ${fmt(r.data_hits.length)} baris data (${fmt(r.tables_scanned)}/${fmt(r.total_tables)} tabel dipindai · ${dur(r.duration_ms)})${r.truncated ? ' · dibatasi maks hasil' : ''}</div>
      </div>
      ${r.schema_hits.length ? `<h3>Temuan Skema (${fmt(r.schema_hits.length)})</h3>
      <div class="table-wrap" style="max-height:280px"><table>
        <thead><tr><th>Jenis</th><th>Tabel</th><th>Nama</th><th>Detail</th><th></th></tr></thead>
        <tbody>${schemaRows}</tbody>
      </table></div>` : ''}
      ${r.data_hits.length ? `<h3>Temuan Isi Data (${fmt(r.data_hits.length)})</h3>
      <div class="table-wrap" style="max-height:360px"><table>
        <thead><tr><th>Tabel</th><th>Kolom Cocok</th><th>Cuplikan Baris</th><th></th></tr></thead>
        <tbody>${dataRows}</tbody>
      </table></div>` : ''}
      ${!total ? '<p class="muted small">Tidak ada yang cocok dengan kata kunci tersebut.</p>' : ''}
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
  tabState.autoPath = `${tabState.dir.replace(/\/$/, '')}/${tbl.replace(/[^\w.-]/g, '_')}_${dumpStamp()}${ext}`;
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
    title: 'Simpan file export',
    defaultPath: $('tab-ex-path').value || undefined,
    filters: f === 'xlsx' ? [{ name: 'Excel (.xlsx)', extensions: ['xlsx'] }] : [{ name: 'CSV (.csv)', extensions: ['csv'] }],
  });
  if (p) $('tab-ex-path').value = p;
});
$('tab-ex-run').onclick = () => busy($('tab-ex-run'), async () => {
  const conn_id = $('tab-ex-conn').value, db_name = $('tab-ex-db').value, table = $('tab-ex-table').value;
  const path = $('tab-ex-path').value.trim(), fileFmt = $('tab-ex-fmt').value;
  if (!conn_id || !db_name || !table) throw 'Pilih koneksi, database, dan tabel sumber.';
  if (!path) throw 'Pilih lokasi file tujuan.';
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
    if (!/sudah ada/.test(String(e))) throw e;
    hideProgress();
    if (!(await dialog({ title: 'Timpa file?', body: `<p>${esc(String(e))} Timpa file tersebut?</p>`, yes: 'Timpa', danger: true }))) return;
    showProgress(`Export ${fileFmt.toUpperCase()}…`, `${db_name}.${table}`);
    r = await api('export_table_tabular', { spec: { ...spec, overwrite: true } });
  } finally { hideProgress(); }
  $('tab-ex-result').innerHTML = `<div class="card"><div class="verdict ok"><div class="big">✓ Export ${esc(r.format.toUpperCase())} selesai</div><div class="detail">${fmt(r.rows)} baris · ${fmt(r.columns)} kolom · ${bytes(r.bytes)} · ${dur(r.duration_ms)}</div></div><p class="small mono">${esc(r.path)}</p></div>`;
  toast(`${fmt(r.rows)} baris diekspor.`, 'ok');
});

$('tab-im-conn').addEventListener('change', safe(async () => { renderTgtWarn('tab-im-warn', $('tab-im-conn').value); await fillDbSelect($('tab-im-conn'), $('tab-im-db')); await fillTableSelect($('tab-im-conn'), $('tab-im-db'), $('tab-im-table')); }));
$('tab-im-db').addEventListener('change', safe(async () => { await fillTableSelect($('tab-im-conn'), $('tab-im-db'), $('tab-im-table')); }));
$('tab-im-browse').onclick = safe(async () => {
  const p = await nativeFileDialog('open', {
    title: 'Pilih file Excel (.xlsx) atau CSV (.csv)',
    multiple: false, directory: false,
    filters: [{ name: 'Spreadsheet (Excel / CSV)', extensions: ['xlsx', 'csv', 'tsv', 'txt'] }],
  });
  if (p) { $('tab-im-path').value = p; $('tab-im-sheet-wrap').hidden = !p.toLowerCase().endsWith('.xlsx'); $('tab-im-delim-wrap').hidden = p.toLowerCase().endsWith('.xlsx'); }
});

function tabularRenderImportMap() {
  const p = tabState.preview;
  if (!p) return;
  const tgtOpts = (sel) => '<option value="">— Lewati kolom ini —</option>' + tabState.tgtCols.map((c) =>
    `<option value="${esc(c.name)}" ${c.name === sel ? 'selected' : ''}>${esc(c.name)} (${esc(c.col_type)})</option>`).join('');
  $('tab-im-map').innerHTML = p.columns.map((cname, idx) => {
    const m = tabState.map[idx] || { target_col: '', empty_as_null: true, trim: true };
    const sampleVal = p.sample_rows.map((r) => r[idx]).find((v) => v != null && v !== '') || '';
    return `<tr data-tim-i="${idx}">
      <td class="mono"><b>${esc(cname)}</b></td>
      <td class="small muted mono">${esc(sampleVal.length > 40 ? sampleVal.slice(0, 40) + '…' : sampleVal || '(kosong)')}</td>
      <td><select data-tim-tgt="${idx}">${tgtOpts(m.target_col)}</select></td>
      <td>
        <label class="check small"><input type="checkbox" data-tim-null="${idx}" ${m.empty_as_null ? 'checked' : ''}> Kosong → NULL</label>
        <label class="check small"><input type="checkbox" data-tim-trim="${idx}" ${m.trim ? 'checked' : ''}> TRIM spasi</label>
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
  if (!path) throw 'Pilih file Excel (.xlsx) atau CSV terlebih dahulu.';
  if (!connId || !dbName || !table) throw 'Pilih koneksi, database, dan tabel tujuan.';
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
  $('tab-im-meta').textContent = `${p.format.toUpperCase()}${p.active_sheet ? ` · Sheet "${p.active_sheet}"` : ''} · ${fmt(p.total_rows)} baris data · ${fmt(p.columns.length)} kolom file → ${dbName}.${table}`;
  tabularAutoMapImport();
  $('tab-im-sample').innerHTML = `<h3>Contoh isi file (maks 10 baris)</h3>
    <div class="table-wrap" style="max-height:220px"><table class="data-table">
      <thead><tr>${p.columns.map((c) => `<th>${esc(c)}</th>`).join('')}</tr></thead>
      <tbody>${p.sample_rows.map((r) => `<tr>${p.columns.map((_, i) => `<td class="mono">${esc(r[i] ?? '')}</td>`).join('')}</tr>`).join('') || '<tr><td class="muted">Tidak ada baris data.</td></tr>'}</tbody>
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
  if (!tabState.preview) throw 'Klik Pratinjau & Petakan Kolom terlebih dahulu.';
  const mappings = tabState.map.map((m, idx) => ({ file_col: idx, target_col: m.target_col, empty_as_null: m.empty_as_null, trim: m.trim })).filter((m) => m.target_col);
  if (!mappings.length) throw 'Petakan minimal satu kolom tujuan.';
  const conn_id = $('tab-im-conn').value, db_name = $('tab-im-db').value, table = $('tab-im-table').value;
  const write_mode = $('tab-im-mode').value, atomic = $('tab-im-atomic').checked;
  const ok = await dialog({
    title: `Impor ${fmt(tabState.preview.total_rows)} baris ke ${table}?`,
    body: `<ul>
      <li>Tujuan: <span class="mono">${esc(db_name)}.${esc(table)}</span></li>
      <li>${fmt(mappings.length)} kolom dipetakan · Mode <b>${esc(write_mode)}</b></li>
      <li>${atomic ? 'Atomik: jika gagal, seluruh baris di-ROLLBACK.' : 'Non-atomik: batch yang sudah ditulis tetap tersimpan.'}</li>
    </ul>`,
    yes: 'Mulai Import',
  });
  if (!ok) return;
  showProgress('Mengimpor data…', `${fmt(tabState.preview.total_rows)} baris → ${table}`);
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
          <div class="big">${r.ok ? '✓ Import selesai' : '✕ Import gagal'}</div>
          <div class="detail">${r.error ? esc(r.error) : `${fmt(r.rows_written)} ditulis · ${fmt(r.rows_skipped)} dilewati · ${dur(r.duration_ms)}`}</div>
        </div>
        ${r.rolled_back ? '<div class="callout warn">↩ <b>ROLLBACK</b> — seluruh perubahan dibatalkan karena gagal di tengah.</div>' : ''}
      </div>`;
    toast(r.ok ? `${fmt(r.rows_written)} baris berhasil diimpor.` : 'Import gagal — lihat detail.', r.ok ? 'ok' : 'err');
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
    ONLY_SRC: ['ok', '+ BARU DI SUMBER'],
    DIFF: ['warn', '~ BERBEDA'],
    ONLY_TGT: ['err', '− HANYA DI TUJUAN'],
    SAME: ['', '= IDENTIK'],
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
        ${t.destructive ? '<span class="badge err">DESTRUKTIF</span>' : ''}
        <span class="grow"></span>
        ${hasSql ? `<span class="small muted mono">${fmt(t.statements.length)} SQL</span>` : ''}
      </div>
      ${t.changes.length ? `<ul class="diff-changes">${t.changes.map((c) => `<li>${esc(c)}</li>`).join('')}</ul>` : ''}
      ${t.warnings.map((w) => `<div class="small ${w.level === 'danger' ? 'danger-text' : 'muted'}" style="margin:4px 0 0 24px">⚠ ${esc(w.message)}</div>`).join('')}
    </div>`;
  }).join('') : `<div class="muted small pad">${totalDiff === 0 && diffState.filter === 'actionable' ? 'Semua tabel sudah identik.' : 'Tidak ada tabel pada filter ini.'}</div>`;

  box.innerHTML = `
    <div class="card">
      <div class="verdict ${totalDiff === 0 ? 'ok' : rep.modified || rep.only_src ? 'warn' : 'info'}">
        <div class="big">${totalDiff === 0 ? '✓ Struktur database identik' : `${fmt(rep.only_src + rep.modified)} tabel siap disinkronkan`}</div>
        <div class="detail">${esc(rep.src_db)} → ${esc(rep.tgt_db)} · ${fmt(rep.same)} identik · ${fmt(rep.modified)} berbeda · ${fmt(rep.only_src)} baru · ${fmt(rep.only_tgt)} hanya di tujuan · ${dur(rep.duration_ms)}</div>
      </div>
      <div class="card-head" style="margin-bottom:8px">
        <div class="tr-chips">
          ${filterBtn('actionable', 'Perlu perhatian', totalDiff)}
          ${filterBtn('DIFF', 'Berbeda', rep.modified)}
          ${filterBtn('ONLY_SRC', 'Baru di sumber', rep.only_src)}
          ${filterBtn('ONLY_TGT', 'Hanya di tujuan', rep.only_tgt)}
          ${filterBtn('SAME', 'Identik', rep.same)}
          ${filterBtn('all', 'Semua', rep.tables.length)}
        </div>
        <div class="actions tight">
          <button type="button" class="btn small" id="diff-sel-safe">Pilih non-destruktif</button>
          <button type="button" class="btn small ghost" id="diff-sel-none">Kosongkan</button>
        </div>
      </div>
      <div>${listHtml}</div>
      <div class="diff-sql-card">
        <div class="card-head">
          <h3>Pratinjau SQL Sinkronisasi (${fmt(plan.statements.length)} statement dari ${fmt(plan.tables.length)} tabel)</h3>
          <button type="button" class="btn small" id="diff-copy" ${plan.statements.length ? '' : 'disabled'}>Salin SQL</button>
        </div>
        <div class="pre-wrap diff-sql-pre"><pre>${sqlPreview ? esc(sqlPreview) : '(Pilih minimal satu tabel yang memiliki perubahan SQL di atas.)'}</pre></div>
        <div class="actions" style="margin-top:10px">
          <button type="button" class="btn ${plan.destructive ? 'danger' : 'go'}" id="diff-apply" ${plan.statements.length ? '' : 'disabled'}>▶ Jalankan Sinkronisasi (${fmt(plan.statements.length)})</button>
        </div>
      </div>
      <div id="diff-sync-res"></div>
    </div>`;
}

async function diffRunCompare() {
  const src_conn = $('diff-src-conn').value, src_db = $('diff-src-db').value;
  const tgt_conn = $('diff-tgt-conn').value, tgt_db = $('diff-tgt-db').value;
  if (!src_conn || !src_db) throw 'Pilih koneksi dan database sumber.';
  if (!tgt_conn || !tgt_db) throw 'Pilih koneksi dan database tujuan.';
  const req = {
    src_conn, src_db, tgt_conn, tgt_db,
    ignore_collation: $('diff-ignore-collation').checked,
    ignore_engine: $('diff-ignore-engine').checked,
    include_drops: $('diff-include-drops').checked,
    tables: [],
  };
  showProgress('Membandingkan skema…', `${src_db} → ${tgt_db}`);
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
    if (plan.statements.length) copyText(plan.statements.map((s) => s.trim().replace(/;+$/, '') + ';').join('\n\n'), 'SQL sinkronisasi disalin ke clipboard.');
    return;
  }
  if (e.target.id === 'diff-apply') {
    safe(async () => {
      const plan = diffSelectedPlan();
      const req = diffState.req;
      if (!req || !plan.statements.length) throw 'Pilih minimal satu tabel untuk disinkronkan.';
      const tc = conns.find((x) => x.id === req.tgt_conn);
      const isProd = tc?.env === 'prod';
      const needAck = plan.destructive || isProd;
      const previewSql = plan.statements.map((s) => s.trim().replace(/;+$/, '') + ';').join('\n\n');
      const ok = await dialog({
        title: `Sinkronkan ${fmt(plan.tables.length)} tabel ke ${req.tgt_db}?`,
        wide: true,
        danger: plan.destructive || isProd,
        yes: 'Jalankan DDL Sekarang',
        ack: needAck ? `Saya sudah meninjau ${fmt(plan.statements.length)} perintah DDL di atas${isProd ? ' pada server PRODUKSI' : ''}.` : null,
        body: `
          <p>Target: <b>${esc(tc?.name || req.tgt_conn)}</b> ${envBadge(tc?.env)} · <span class="mono">${esc(req.tgt_db)}</span></p>
          <p class="hint">Perintah DDL dijalankan dalam strict mode. Catatan MariaDB: DDL meng-commit otomatis per statement.</p>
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
          <div class="big">${res.ok ? `✓ ${fmt(res.executed.length)} statement berhasil dijalankan` : '✕ Sinkronisasi berhenti karena error'}</div>
          <div class="detail">${res.error ? `${esc(res.error)} (${fmt(res.executed.length)} selesai sebelum gagal)` : dur(res.duration_ms)}</div>
        </div>
        ${res.failed_statement ? `<div class="pre-wrap"><pre>${esc(res.failed_statement)}</pre></div>` : ''}
        <div class="actions tight"><button type="button" class="btn small" id="diff-recheck">Bandingkan Ulang</button></div>`;
      if ($('diff-recheck')) $('diff-recheck').onclick = () => busy($('diff-recheck'), diffRunCompare);
      toast(res.ok ? 'Sinkronisasi skema selesai.' : 'Sinkronisasi gagal — periksa detail error.', res.ok ? 'ok' : 'err');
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
    <div class="stat"><div class="k">Koneksi aktif</div><div class="v">${fmt(st.threads_connected)}<span class="small muted"> / ${fmt(st.max_connections)}</span></div></div>
    <div class="stat"><div class="k">Query berjalan</div><div class="v">${fmt(st.threads_running)}</div></div>
    <div class="stat"><div class="k">Antre row lock</div><div class="v">${st.row_lock_waits ? `<span class="danger-text">${fmt(st.row_lock_waits)}</span>` : '0'}</div></div>
    <div class="stat"><div class="k">Slow queries</div><div class="v">${fmt(st.slow_queries)}</div></div>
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
      <h3>Daftar Proses (${fmt(rows.length)} dari ${fmt(snap.processes.length)})</h3>
      <span class="small muted">Waktu server: <span class="mono">${esc(snap.server_time || '—')}</span></span>
    </div>
    <div class="table-wrap" style="max-height:520px"><table>
      <thead><tr><th>ID</th><th>User / Host</th><th>DB</th><th>Command</th><th>Waktu</th><th>State</th><th>Query SQL</th><th>Aksi</th></tr></thead>
      <tbody>${rows.length ? rows.map((p) => {
        const tcls = p.command.toLowerCase() === 'sleep' ? '' : p.time >= 30 ? 'mon-time-crit' : p.time >= 5 ? 'mon-time-slow' : '';
        const dis = p.is_self || p.is_system;
        const whyDis = p.is_self ? 'Sesi monitor sendiri' : p.is_system ? 'Proses internal server' : '';
        const tags = (p.is_self ? ' <span class="badge info">Sesi ini</span>' : '') + (p.is_system ? ' <span class="badge">Sistem</span>' : '');
        return `<tr>
          <td class="mono num">${esc(p.id)}</td>
          <td><div><b>${esc(p.user)}</b>${tags}</div><div class="small muted mono">${esc(p.host)}</div></td>
          <td class="mono small">${esc(p.db || '—')}</td>
          <td><span class="badge ${p.command.toLowerCase() === 'sleep' ? '' : 'ok'}">${esc(p.command)}</span></td>
          <td class="num mon-time ${tcls}">${fmt(p.time)} dtk</td>
          <td class="small muted">${esc(p.state || '—')}</td>
          <td>${p.info ? `<button type="button" class="mon-sql-btn" data-msql="${esc(p.id)}" title="Klik untuk melihat SQL lengkap">${esc(p.info)}</button>` : '<span class="muted small">—</span>'}</td>
          <td class="actions tight">
            <button type="button" class="btn small" data-mkill="query" data-mid="${esc(p.id)}" ${dis ? `disabled title="${esc(whyDis)}"` : 'title="Hentikan query yang sedang berjalan (KILL QUERY)"'}>Stop Query</button>
            <button type="button" class="btn small danger ghost" data-mkill="connection" data-mid="${esc(p.id)}" ${dis ? `disabled title="${esc(whyDis)}"` : 'title="Putuskan koneksi ini (KILL CONNECTION)"'}>Putus</button>
          </td>
        </tr>`;
      }).join('') : '<tr><td colspan="8" class="muted">Tidak ada proses yang cocok dengan filter.</td></tr>'}</tbody>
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
      title: `SQL Proses #${p.id} (${p.user}@${p.host})`,
      wide: true,
      yes: 'Salin SQL',
      no: 'Tutup',
      body: `<div class="pre-wrap" style="max-height:360px;overflow:auto"><pre>${esc(p.info)}</pre></div>`,
    }).then((yes) => { if (yes) copyText(p.info, 'SQL proses disalin.'); });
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
      title: mode === 'query' ? `Hentikan query proses #${pid}?` : `Putuskan koneksi proses #${pid}?`,
      danger: true,
      yes: mode === 'query' ? 'Stop Query' : 'Putus Koneksi',
      ack: isProd ? `Saya yakin menghentikan proses #${pid} di server PRODUKSI` : null,
      body: `<ul>
        <li>Server: <b>${esc(c?.name || connId)}</b> ${envBadge(c?.env)}</li>
        <li>User: <span class="mono">${esc(p?.user || '-')}@${esc(p?.host || '-')}</span> · DB: <span class="mono">${esc(p?.db || '-')}</span> · Durasi: ${fmt(p?.time || 0)} dtk</li>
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
window.addEventListener('error', (e) => fail('Kesalahan tak terduga: ' + e.message));
window.addEventListener('unhandledrejection', (e) => fail(e.reason));
window.addEventListener('beforeunload', (e) => { if (isDirty() || qg.tabs.some((t) => t.inTx)) { e.preventDefault(); e.returnValue = ''; } });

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
