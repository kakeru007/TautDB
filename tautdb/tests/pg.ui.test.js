// E2E DB Designer untuk PostgreSQL. Dilewati tanpa ADS_PG (mis. 127.0.0.1:5499, user postgres, password ADS_PW).
//   docker run -d --rm --name tautdb_pg_it -e POSTGRES_PASSWORD=testpw -p 5499:5432 postgres:17-alpine
//   cargo run --example ui_bridge -- 1437 &   # lalu:
//   ADS_PG=127.0.0.1:5499 ADS_PW=testpw BRIDGE_PORT=1437 node pg.ui.test.js
if (!process.env.ADS_PG) { console.log('ADS_PG tidak diset — test PostgreSQL dilewati.'); process.exit(0); }
const [PG_HOST, PG_PORT] = process.env.ADS_PG.split(':');
const PORT = process.env.BRIDGE_PORT || '1437';
const { chromium } = require(process.env.PLAYWRIGHT_CORE || 'playwright-core');
const S = process.env.SHOTS_DIR || require('os').tmpdir();
(async () => {
  const browser = await chromium.launch({ executablePath: process.env.CHROME_PATH || undefined });
  const page = await browser.newPage({ viewport: { width: 1460, height: 920 } });
  const errs = [];
  page.on('pageerror', (e) => errs.push('pageerror: ' + e.message));
  page.on('console', (m) => { if (m.type() === 'error') errs.push('console: ' + m.text()); });
  const step = (m) => console.log('▶ ' + m);
  const toasts = () => page.locator('.toast').allTextContents();
  await page.goto(`http://127.0.0.1:${PORT}/`);
  const saved = await page.evaluate(([h, p, pw]) => window.__TAURI__.core.invoke('call', { cmd: 'save_connection', args: { conn: { id: '', name: 'pg-it', engine: 'postgres', host: h, port: Number(p), user: 'postgres', pass: pw, default_db: '', role: 'dev', env: 'dev' } } }), [PG_HOST, PG_PORT, process.env.ADS_PW || 'testpw']);
  // Idempoten: bersihkan sisa run sebelumnya (di CI database selalu baru).
  await page.evaluate((cid) => window.__TAURI__.core.invoke('call', { cmd: 'query_run', args: { spec: { session: 'e2e-clean', conn_id: cid, db: '', sql: 'DROP SCHEMA IF EXISTS ui_it CASCADE', mode: 'auto', max_rows: 1, confirmed: true } } }), saved.id || saved);
  await page.reload();
  await page.click('button.nav[data-view="designer"]');
  await page.waitForFunction(() => [...document.getElementById('ds-conn').options].some((o) => o.text.includes('pg-it')));
  const id = await page.evaluate(() => [...document.getElementById('ds-conn').options].find((o) => o.text.includes('pg-it')).value);
  await page.evaluate((id) => { const s = document.getElementById('ds-conn'); s.value = id; s.dispatchEvent(new Event('change', { bubbles: true })); }, id);
  await page.waitForSelector('#ds-db-current', { timeout: 15000 });
  await page.waitForTimeout(1500);
  if (!(await page.locator('#ds-db-pane').isVisible())) await page.click('#ds-db-current');
  await page.waitForSelector('#ds-new-db:not([hidden])');
  step('tombol + Schema tampil untuk PostgreSQL');
  await page.click('#ds-new-db');
  await page.fill('#nd-name', 'ui_it');
  await page.click('#dialog-yes');
  await page.locator('#ds-db-current[data-db="ui_it"]').waitFor({ timeout: 15000 });
  step('schema dibuat & dipilih');
  await page.waitForSelector('#ds-new-table:not([hidden])');
  await page.click('#ds-new-table');
  await page.waitForSelector('#ds-cols');
  const headers = await page.locator('table.grid-edit thead th').allTextContents();
  console.log('  header kolom:', JSON.stringify(headers));
  if (headers.includes('Unsigned')) throw new Error('kolom Unsigned seharusnya tidak ada untuk PostgreSQL');
  if (await page.locator('.move').count()) throw new Error('tombol pindah kolom seharusnya tidak ada');
  const types = await page.locator('#ds-cols tr').first().locator('select[data-f=data_type] option').allTextContents();
  if (!types.includes('CHARACTER VARYING') || types.includes('TINYINT')) throw new Error('daftar tipe bukan PostgreSQL: ' + types.join());
  step('editor kolom PostgreSQL (tanpa Unsigned/pindah, tipe PG)');
  await page.fill('#ds-name', 'pegawai');
  await page.click('#ds-add-col');
  await page.locator('#ds-cols tr').nth(1).locator('input[data-f=name]').fill('nama');
  await page.locator('#ds-cols tr').nth(1).locator('input[data-f=name]').dispatchEvent('change');
  await page.locator('#ds-cols tr').nth(1).locator('select[data-f=nullable], input[data-f=nullable]').first().uncheck();
  await page.screenshot({ path: S + '/pg_designer_cols.png' });
  await page.click('#ds-save');
  await page.locator('#dialog-yes').waitFor({ state: 'visible' });
  const sqlShown = await page.locator('#dialog-box pre').first().textContent();
  console.log('  SQL pratinjau:\n' + sqlShown.split('\n').map((l) => '    ' + l).join('\n'));
  if (!/CREATE TABLE "ui_it"."pegawai"/.test(sqlShown) || !/IDENTITY/.test(sqlShown)) throw new Error('SQL pratinjau bukan PostgreSQL');
  await page.click('#dialog-yes');
  await page.waitForFunction(() => document.getElementById('ds-dirty')?.textContent === '', null, { timeout: 15000 });
  step('tabel dibuat');
  // Ubah: tambah kolom + simpan
  await page.click('#ds-add-col');
  await page.locator('#ds-cols tr').last().locator('input[data-f=name]').fill('gaji');
  await page.locator('#ds-cols tr').last().locator('input[data-f=name]').dispatchEvent('change');
  await page.locator('#ds-cols tr').last().locator('select[data-f=data_type]').selectOption('NUMERIC');
  await page.click('#ds-save');
  await page.locator('#dialog-yes').waitFor({ state: 'visible' });
  const sql2 = await page.locator('#dialog-box pre').first().textContent();
  console.log('  SQL ALTER:\n' + sql2.split('\n').map((l) => '    ' + l).join('\n'));
  if (!/ADD COLUMN "gaji" NUMERIC\(12,2\)/.test(sql2)) throw new Error('ALTER tidak sesuai');
  await page.click('#dialog-yes');
  await page.waitForFunction(() => document.getElementById('ds-dirty')?.textContent === '', null, { timeout: 15000 });
  step('kolom ditambah');
  // Tab Index/FK/Opsi tampil tanpa error
  for (const t of ['idx', 'fk', 'opt', 'ddl', 'data']) { await page.click(`.tab[data-tab="${t}"]`); await page.waitForTimeout(400); }
  await page.click('.tab[data-tab="opt"]');
  if (await page.locator('#ds-engine').count()) throw new Error('opsi Engine MySQL tidak boleh tampil');
  await page.click('.tab[data-tab="idx"]');
  const kinds = await page.locator('#ds-idx select[data-f=kind] option').allTextContents();
  console.log('  jenis index:', kinds.join());
  if (kinds.includes('FULLTEXT')) throw new Error('FULLTEXT tidak boleh ada');
  await page.screenshot({ path: S + '/pg_designer_idx.png' });
  step('tab Index/FK/Opsi/DDL/Data OK');
  // Editor Fungsi PostgreSQL: buat dari template, lalu jalankan (mode baca saja).
  await page.locator('#ds-kind [data-kind="FUNCTION"]').click();
  await page.click('#ds-new-table');
  await page.waitForSelector('#obj-save');
  if (await page.locator('#obj-strip').count()) throw new Error('opsi Hapus DEFINER tidak boleh tampil untuk PostgreSQL');
  await page.click('#obj-save');
  await page.locator('#ds-tables .item[data-obj="fn_baru(p_nilai integer)"]').waitFor({ timeout: 15000 });
  step('fungsi dibuat dari template PostgreSQL');
  await page.click('[data-otab="run"]');
  await page.fill('[data-rt-arg="0"]', '21');
  await page.click('#rt-run');
  await page.waitForFunction(() => /42/.test(document.getElementById('rt-out')?.textContent || ''), null, { timeout: 15000 });
  step('fungsi dijalankan: fn_baru(21) = 42');
  await page.locator('#ds-kind [data-kind="TABLE"]').click();
  // Menu klik-kanan schema: Bandingkan Skema & Export (.sql) juga untuk PostgreSQL.
  if (!(await page.locator('#ds-db-pane').isVisible())) await page.click('#ds-db-current');
  await page.locator('#ds-dbs [data-db="ui_it"]').click({ button: 'right' });
  const menu = await page.locator('#ctx-menu .ctx-item').allTextContents();
  console.log('  menu schema:', JSON.stringify(menu));
  if (!menu.some((m) => /Bandingkan Skema|Compare Schema/.test(m))) throw new Error('menu Bandingkan Skema tidak ada untuk PostgreSQL');
  const exp = menu.findIndex((m) => /Export Schema \(\.sql\)/.test(m));
  if (exp < 0) throw new Error('menu Export Schema (.sql) tidak ada untuk PostgreSQL');
  await page.locator('#ctx-menu .ctx-item').nth(exp).click();
  await page.waitForFunction(() => document.getElementById('dump-ex-db')?.value === 'ui_it', null, { timeout: 15000 });
  step('menu schema → Export Schema (.sql) membuka Export dengan schema terpilih');
  console.log('errors:', JSON.stringify(errs));
  await browser.close();
  if (errs.length) process.exit(2);
})().catch(async (e) => { console.error('GAGAL:', e.message); process.exit(1); });
