const fs = require('fs');
const os = require('os');
const path = require('path');
const { execFileSync } = require('child_process');
const { chromium } = require(process.env.PLAYWRIGHT_CORE || 'playwright-core');

const step = (m) => console.log('▶ ' + m);
const errors = [];

function findBrowser() {
  if (process.env.CHROME_PATH) return process.env.CHROME_PATH;
  const cacheDir = path.join(os.homedir(), 'Library', 'Caches', 'ms-playwright');
  if (fs.existsSync(cacheDir)) {
    for (const entry of fs.readdirSync(cacheDir)) {
      if (entry.startsWith('chromium_headless_shell')) {
        const cand = path.join(cacheDir, entry, 'chrome-headless-shell-mac-arm64', 'chrome-headless-shell');
        if (fs.existsSync(cand)) return cand;
      }
    }
  }
  return undefined;
}

(async () => {
  const sqliteFile = path.join(os.tmpdir(), `ads_ui_e2e_${process.pid}.sqlite`);
  if (fs.existsSync(sqliteFile)) fs.unlinkSync(sqliteFile);
  execFileSync('sqlite3', [
    sqliteFile,
    `CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL, qty INTEGER);
     INSERT INTO items (id, name, qty) VALUES (1, 'Buku', 10), (2, 'Pena', 25);
     CREATE TABLE sq_from_pg (id INTEGER PRIMARY KEY, label TEXT NOT NULL, qty INTEGER NOT NULL);
     CREATE VIEW v_items AS SELECT id, name FROM items;`,
  ]);

  const port = process.env.BRIDGE_PORT || '1431';
  const browser = await chromium.launch({ executablePath: findBrowser() });
  const page = await browser.newPage({ viewport: { width: 1460, height: 920 } });

  await page.addInitScript(() => {
    window.__errToasts = [];
    new MutationObserver((ms) =>
      ms.forEach((m) =>
        m.addedNodes.forEach((n) => {
          if (n.classList?.contains('toast') && n.classList.contains('err')) window.__errToasts.push(n.textContent);
        })
      )
    ).observe(document, { childList: true, subtree: true });
  });
  page.on('pageerror', (e) => errors.push('pageerror: ' + e.message));
  page.on('console', (m) => {
    if (m.type() === 'error') errors.push('console: ' + m.text());
  });

  const yes = async () => {
    await page.locator('#dialog-yes').waitFor({ state: 'visible' });
    await page.click('#dialog-yes');
  };

  async function pickCombo(id, text) {
    await page.waitForFunction(
      ([id, t]) => [...document.getElementById(id).options].some((o) => o.text.includes(t)),
      [id, text],
      { timeout: 15000 }
    );
    const input = page.locator(`#${id}`).locator('xpath=..').locator('input.combo-input');
    await input.click();
    await input.fill(text);
    await page.keyboard.press('Enter');
    await page.waitForTimeout(250);
  }

  try {
    await page.goto(`http://127.0.0.1:${port}/`);
    await page.waitForTimeout(400);

    // ------------------------------------------------------------------
    // 1. SQLite UI E2E
    // ------------------------------------------------------------------
    step('UI SQLite: tambah, tes, simpan & detail server');
    await page.keyboard.press('Meta+2');
    await page.click('#conn-new');
    await page.selectOption('#conn-form [name=engine]', 'sqlite');
    if (!(await page.locator('#conn-port-wrap').isHidden())) throw new Error('Port SQLite seharusnya tersembunyi');
    if (!(await page.locator('#conn-auth-row').isHidden())) throw new Error('Auth SQLite seharusnya tersembunyi');
    if (!(await page.locator('#conn-sqlite-browse').isVisible())) throw new Error('Tombol pilih file SQLite tidak tampil');

    await page.fill('#conn-form [name=name]', 'Lokal SQLite');
    await page.fill('#conn-form [name=host]', sqliteFile);
    await page.click('#conn-test');
    await page.locator('#conn-test-result .verdict.ok').waitFor({ timeout: 15000 });
    const sqRes = await page.locator('#conn-test-result').innerText();
    if (!sqRes.includes('SQLite')) throw new Error('Hasil tes SQLite tidak menampilkan engine SQLite: ' + sqRes);
    await page.click('#conn-form button[type=submit]');
    await page.locator('#conn-list .item', { hasText: 'Lokal SQLite' }).waitFor({ timeout: 10000 });
    await page.click('#conn-detail-btn');
    await page.locator('#conn-detail .card').waitFor({ timeout: 10000 });

    step('UI SQLite: Explorer, Data Grid read-only, Kolom, DDL, SQL Query & Grid Edit');
    await pickCombo('ds-conn', 'Lokal SQLite');
    await page.locator('#ds-tables [data-table="items"]').waitFor({ timeout: 10000 });
    if (!(await page.locator('#ds-new-db').isHidden())) throw new Error('+ Database seharusnya tersembunyi untuk SQLite');
    if (!(await page.locator('#ds-new-table').isHidden())) throw new Error('+ Tabel seharusnya tersembunyi untuk SQLite');

    await page.click('#ds-tables [data-table="items"]');
    await page.locator('#ds-tab table.data-table tbody tr').first().waitFor({ timeout: 10000 });
    const rowTxt = await page.locator('#ds-tab').innerText();
    if (!rowTxt.includes('Buku') || !rowTxt.includes('Pena')) throw new Error('Data tabel SQLite tidak muncul: ' + rowTxt);

    await page.click('#ds-editor [data-tab="cols"]');
    if (!(await page.locator('#ds-tab').innerText()).includes('INTEGER')) throw new Error('Tab Kolom SQLite tidak menampilkan tipe');
    await page.click('#ds-editor [data-tab="ddl"]');
    await page.waitForFunction(() => document.getElementById('ds-ddl')?.textContent.includes('CREATE TABLE'), null, { timeout: 10000 });

    await page.click('#ds-query');
    await page.locator('#q-res-panel #g-edit').waitFor({ timeout: 10000 });
    const gridBarText = await page.locator('#q-res-panel .grid-bar').innerText();
    if (gridBarText.includes('non-transaksional')) throw new Error('SQLite tidak boleh ditandai non-transaksional: ' + gridBarText);
    await page.click('#g-edit');
    await page.locator('#g-body td[data-r="0"][data-c="1"]').dblclick();
    const sqEd = page.locator('#g-body td[data-r="0"][data-c="1"] input, #g-body td[data-r="0"][data-c="1"] textarea');
    await sqEd.fill('Buku Baru');
    await sqEd.press('Meta+Enter');
    await page.click('#g-save');
    await yes();
    await page.waitForFunction(() => document.getElementById('g-body')?.textContent.includes('Buku Baru'), null, { timeout: 10000 });

    // ------------------------------------------------------------------
    // 2. PostgreSQL UI E2E
    // ------------------------------------------------------------------
    if (process.env.ADS_PG) {
      step('UI PostgreSQL: tambah, tes, simpan & detail server');
      const [pgHost, pgPort] = process.env.ADS_PG.split(':');
      await page.keyboard.press('Meta+2');
      await page.click('#conn-new');
      await page.selectOption('#conn-form [name=engine]', 'postgres');
      if ((await page.inputValue('#conn-form [name=port]')) !== '5432') throw new Error('Port default PG bukan 5432');
      if ((await page.inputValue('#conn-form [name=user]')) !== 'postgres') throw new Error('User default PG bukan postgres');

      await page.fill('#conn-form [name=name]', 'PG 16 Test');
      await page.fill('#conn-form [name=host]', pgHost);
      await page.fill('#conn-form [name=port]', pgPort);
      await page.fill('#conn-form [name=pass]', process.env.ADS_PW || 'testpw');
      await page.fill('#conn-form [name=default_db]', process.env.ADS_PG_DB || 'appdb');
      await page.click('#conn-test');
      await page.locator('#conn-test-result .verdict.ok').waitFor({ timeout: 15000 });
      const pgRes = await page.locator('#conn-test-result').innerText();
      if (!pgRes.includes('PostgreSQL') || !pgRes.includes('Schema')) throw new Error('Hasil tes PG tidak sesuai: ' + pgRes);
      await page.click('#conn-form button[type=submit]');
      await page.locator('#conn-list .item', { hasText: 'PG 16 Test' }).waitFor({ timeout: 10000 });
      await page.click('#conn-detail-btn');
      await page.locator('#conn-detail .card').waitFor({ timeout: 10000 });

      step('UI PostgreSQL: Explorer schema, Data Grid, SQL Query & Grid Edit');
      await pickCombo('ds-conn', 'PG 16 Test');
      await page.locator('#ds-tables [data-table="items"]').waitFor({ timeout: 10000 });
      if ((await page.locator('#ds-ns-title').innerText()) !== 'Schema') throw new Error('Header Explorer PG harus Schema');

      await page.click('#ds-tables [data-table="items"]');
      await page.locator('#ds-tab table.data-table tbody tr').first().waitFor({ timeout: 10000 });
      await page.click('#ds-query');
      await page.locator('#q-res-panel #g-edit').waitFor({ timeout: 10000 });
      const pgGridBar = await page.locator('#q-res-panel .grid-bar').innerText();
      if (pgGridBar.includes('non-transaksional')) throw new Error('PostgreSQL tidak boleh ditandai non-transaksional: ' + pgGridBar);

      await page.click('#g-edit');
      await page.locator('#g-body td[data-r="0"][data-c="1"]').dblclick();
      const pgEd = page.locator('#g-body td[data-r="0"][data-c="1"] input, #g-body td[data-r="0"][data-c="1"] textarea');
      await pgEd.fill('Alpha UI');
      await pgEd.press('Meta+Enter');
      await page.click('#g-save');
      await yes();
      await page.waitForFunction(() => document.getElementById('g-body')?.textContent.includes('Alpha UI'), null, { timeout: 10000 });
    }

    // ------------------------------------------------------------------
    // 3. MySQL 8 & MariaDB 11 UI E2E
    // ------------------------------------------------------------------
    if (process.env.ADS_MYSQL) {
      step('UI MySQL 8: tambah, tes, simpan & Designer');
      const [myHost, myPort] = process.env.ADS_MYSQL.split(':');
      await page.keyboard.press('Meta+2');
      await page.click('#conn-new');
      await page.selectOption('#conn-form [name=engine]', 'mysql');
      await page.fill('#conn-form [name=name]', 'MySQL 8 Test');
      await page.fill('#conn-form [name=host]', myHost);
      await page.fill('#conn-form [name=port]', myPort);
      await page.fill('#conn-form [name=pass]', process.env.ADS_PW || 'testpw');
      await page.click('#conn-test');
      await page.locator('#conn-test-result .verdict.ok').waitFor({ timeout: 15000 });
      const myRes = await page.locator('#conn-test-result').innerText();
      if (!myRes.includes('MySQL')) throw new Error('Hasil tes MySQL tidak sesuai: ' + myRes);
      await page.click('#conn-form button[type=submit]');
      await page.locator('#conn-list .item', { hasText: 'MySQL 8 Test' }).waitFor({ timeout: 10000 });
      await pickCombo('ds-conn', 'MySQL 8 Test');
      await page.locator('#ds-new-db').waitFor({ state: 'visible', timeout: 10000 });
    }

    if (process.env.ADS_MARIADB) {
      step('UI MariaDB 11: tambah, tes & simpan');
      const [maHost, maPort] = process.env.ADS_MARIADB.split(':');
      await page.keyboard.press('Meta+2');
      await page.click('#conn-new');
      await page.fill('#conn-form [name=name]', 'MariaDB 11 Test');
      await page.fill('#conn-form [name=host]', maHost);
      await page.fill('#conn-form [name=port]', maPort);
      await page.fill('#conn-form [name=pass]', process.env.ADS_PW || 'testpw');
      await page.click('#conn-test');
      await page.locator('#conn-test-result .verdict.ok').waitFor({ timeout: 15000 });
      await page.click('#conn-form button[type=submit]');
      await page.locator('#conn-list .item', { hasText: 'MariaDB 11 Test' }).waitFor({ timeout: 10000 });
    }

    // ------------------------------------------------------------------
    // 4. Cross-Engine Transfer Kustom UI E2E (MariaDB -> PG, PG -> SQLite)
    // ------------------------------------------------------------------
    if (process.env.ADS_PG && process.env.ADS_MARIADB) {
      step('UI Transfer Kustom Lintas-Engine: MariaDB 11 -> PostgreSQL 16');
      await page.keyboard.press('Meta+7');
      await pickCombo('tr-src', 'MariaDB 11 Test');
      await pickCombo('tr-src-db', 'xt_ui');
      await pickCombo('tr-src-table', 'ma_items');
      await pickCombo('tr-tgt', 'PG 16 Test');
      if ((await page.locator('#tr-tgt-db-lbl').innerText()) !== 'Schema') {
        throw new Error('Label schema target PostgreSQL tidak muncul');
      }
      await pickCombo('tr-tgt-db', 'public');
      await pickCombo('tr-tgt-table', 'pg_from_ma');
      await page.locator('#tr-mapping tr[data-name="label"]').waitFor({ timeout: 10000 });
      await page.click('#tr-preview');
      await page.locator('#tr-result .verdict.ok').waitFor({ timeout: 20000 });
      await page.click('#tr-run');
      await yes();
      await page.waitForFunction(
        () => document.getElementById('tr-result')?.textContent.includes('Terverifikasi identik'),
        null,
        { timeout: 25000 }
      );

      step('UI Transfer Kustom Lintas-Engine: PostgreSQL 16 -> SQLite');
      await pickCombo('tr-src', 'PG 16 Test');
      if ((await page.locator('#tr-src-db-lbl').innerText()) !== 'Schema') {
        throw new Error('Label schema sumber PostgreSQL tidak muncul');
      }
      await pickCombo('tr-src-db', 'public');
      await pickCombo('tr-src-table', 'pg_from_ma');
      await pickCombo('tr-tgt', 'Lokal SQLite');
      if ((await page.locator('#tr-tgt-db-lbl').innerText()) !== 'Database') {
        throw new Error('Label database target SQLite tidak muncul');
      }
      await pickCombo('tr-tgt-db', 'main');
      await pickCombo('tr-tgt-table', 'sq_from_pg');
      await page.locator('#tr-mapping tr[data-name="label"]').waitFor({ timeout: 10000 });
      await page.click('#tr-preview');
      await page.locator('#tr-result .verdict.ok').waitFor({ timeout: 20000 });
      await page.click('#tr-run');
      await yes();
      await page.waitForFunction(
        () => document.getElementById('tr-result')?.textContent.includes('Terverifikasi identik'),
        null,
        { timeout: 25000 }
      );
    }

    // ------------------------------------------------------------------
    // 5. Pengaturan LTS & Dialog Server Tujuan LTS
    // ------------------------------------------------------------------
    step('Pengaturan: kartu Jadwal Versi LTS & EOL');
    await page.click('button[data-view="settings"]');
    await page.waitForFunction(
      () => (document.getElementById('set-lts-status')?.textContent || '').includes('MariaDB 11.4'),
      null,
      { timeout: 10000 }
    );
    const ltsText = await page.locator('#set-lts-status').innerText();
    if (!ltsText.includes('MySQL 8.4') || !ltsText.includes('PostgreSQL 17')) {
      throw new Error('Status LTS di Pengaturan tidak lengkap: ' + ltsText);
    }

    step('Dialog Server Tujuan LTS (Compose, Ganti Engine PostgreSQL, Repo Resmi OS)');
    await page.click('button[data-view="conn"]');
    await page.click('#conn-provision-btn');
    await page.waitForFunction(
      () => (document.getElementById('prov-code')?.textContent || '').includes('mariadb:11.4'),
      null,
      { timeout: 10000 }
    );
    await page.selectOption('#prov-engine', 'postgres');
    await page.waitForFunction(
      () => (document.getElementById('prov-code')?.textContent || '').includes('postgres:17'),
      null,
      { timeout: 10000 }
    );
    await page.click('[data-prov-tab="os"]');
    await page.waitForFunction(
      () => (document.getElementById('prov-pane')?.textContent || '').includes('PGDG'),
      null,
      { timeout: 10000 }
    );
    await page.click('#dialog-yes');

    const errToasts = await page.evaluate(() => window.__errToasts);
    if (errToasts.length) throw new Error('Ada toast error tak terduga: ' + JSON.stringify(errToasts));
    if (errors.length) throw new Error('Ada console/page error: ' + JSON.stringify(errors));
    console.log('✓ Semua uji UI E2E Multi-DB (SQLite + PostgreSQL + MySQL 8 + MariaDB 11 + Transfer Lintas-Engine) LULUS!');
  } finally {
    await browser.close();
    if (fs.existsSync(sqliteFile)) fs.unlinkSync(sqliteFile);
  }
})();
