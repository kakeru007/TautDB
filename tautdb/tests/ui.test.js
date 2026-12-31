let PAGE;
const { chromium } = require(process.env.PLAYWRIGHT_CORE || 'playwright-core');
const OUT = process.env.SHOTS_DIR || require('os').tmpdir();
const errors = [];
const step = (m) => console.log('▶ ' + m);

(async () => {
  const browser = await chromium.launch({ executablePath: process.env.CHROME_PATH || undefined });
  const page = await browser.newPage({ viewport: { width: 1460, height: 920 } });
  PAGE = page;
  // Rekam setiap toast error (aplikasi menangkap error JS lalu menampilkannya sebagai toast).
  await page.addInitScript(() => {
    window.__errToasts = [];
    new MutationObserver((ms) => ms.forEach((m) => m.addedNodes.forEach((n) => { if (n.classList?.contains('toast') && n.classList.contains('err')) window.__errToasts.push(n.textContent); })))
      .observe(document, { childList: true, subtree: true });   // `document` selalu ada, documentElement belum tentu
  });
  page.on('pageerror', (e) => errors.push('pageerror: ' + e.message));
  page.on('console', (m) => { if (m.type() === 'error') errors.push('console: ' + m.text()); });
  const toastErr = async () => (await page.locator('.toast.err').allTextContents());
  const shot = (n) => page.screenshot({ path: `${OUT}/${n}.png` });
  // Tunggu sampai penyimpanan designer SELESAI: penanda "belum disimpan" hilang. (Jangan menunggu `.toast.ok`
  // — toast dari langkah sebelumnya bisa masih tampil sehingga menghasilkan race.)
  const saved = () => page.waitForFunction(() => document.getElementById('ds-dirty')?.textContent === '', null, { timeout: 15000 });
  const yes = async () => { await page.locator('#dialog-yes').waitFor({ state: 'visible' }); await page.click('#dialog-yes'); };
  // Daftar database diciutkan setelah satu dipilih: buka pemilihnya dulu bila tersembunyi.
async function pickDb(name) {
  if (!(await page.locator('#ds-db-pane').isVisible())) await page.click('#ds-db-current');
  await page.locator(`#ds-dbs [data-db="${name}"]`).click();
  await page.locator(`#ds-db-current[data-db="${name}"]`).waitFor();
}
// Pilih opsi pada <select> yang diperkaya combo (tanpa id) lewat kotak pencarian, seperti pengguna.
async function cpick(sel, text) {
    const input = sel.locator('xpath=..').locator('input.combo-input');
    await input.click();
    await input.fill(text);
    await page.keyboard.press('Enter');
    await page.waitForTimeout(150);
  }
async function pick(id, text) {
    await page.waitForFunction(([id, t]) => [...document.getElementById(id).options].some((o) => o.text.includes(t)), [id, text], { timeout: 15000 });
    const input = page.locator(`#${id}`).locator('xpath=..').locator('input.combo-input');
    await input.click();
    await input.fill(text);
    await page.keyboard.press('Enter');
    await page.waitForTimeout(250);
  }

  await page.goto('http://127.0.0.1:1430/');
  await page.waitForTimeout(500);

  step('Navigasi: submenu Migrasi');
  const migParent = page.locator('#nav-migrasi .nav-parent');
  const migMenu = page.locator('#nav-migrasi-menu');
  await migParent.click();
  await migMenu.waitFor({ state: 'visible' });
  if ((await migParent.getAttribute('aria-expanded')) !== 'true') throw new Error('aria-expanded submenu tidak true');
  await shot('00-nav-submenu');
  await page.mouse.click(700, 500);   // klik di luar menutup submenu
  await migMenu.waitFor({ state: 'hidden' });
  await migParent.click();
  await migMenu.locator('[data-view=clone]').click();
  await migMenu.waitFor({ state: 'hidden' });
  if (!(await page.locator('#view-clone').evaluate((e) => e.classList.contains('active')))) throw new Error('view Clone tidak aktif');
  if (!(await migParent.evaluate((e) => e.classList.contains('active')))) throw new Error('induk Migrasi tidak ditandai aktif');
  await migParent.press('ArrowDown');   // keyboard: buka + fokus item aktif, Esc menutup & kembali ke induk
  await migMenu.waitFor({ state: 'visible' });
  if ((await page.evaluate(() => document.activeElement?.dataset.view)) !== 'clone') throw new Error('fokus submenu bukan item aktif');
  await page.keyboard.press('Escape');
  await migMenu.waitFor({ state: 'hidden' });
  await page.keyboard.press('Meta+1');
  if (await migParent.evaluate((e) => e.classList.contains('active'))) throw new Error('induk Migrasi masih aktif di Beranda');

  step('Explorer: sembunyikan/tampilkan tidak menjepit konten');
  const mainW = () => page.locator('#main').evaluate((e) => e.getBoundingClientRect().width);
  const wShown = await mainW();
  await page.click('#explorer-toggle');
  await page.locator('#explorer').waitFor({ state: 'hidden' });
  if ((await page.getAttribute('#explorer-toggle', 'aria-pressed')) !== 'false') throw new Error('tombol explorer tidak berstatus tersembunyi');
  if ((await mainW()) < wShown + 200) throw new Error('konten tidak melebar saat explorer disembunyikan: ' + (await mainW()));
  await shot('00-explorer-hidden');
  await page.keyboard.press('Meta+b');
  await page.locator('#explorer').waitFor({ state: 'visible' });
  if (Math.abs((await mainW()) - wShown) > 1) throw new Error('lebar konten tidak kembali setelah explorer ditampilkan');

  step('Koneksi: tambah sumber 10.1 & tujuan 11.4');
  await page.keyboard.press('Meta+2');
  for (const [name, port, role] of [['Lama 10.1', '3391', 'source'], ['Baru 11.4', '3392', 'target']]) {
    await page.click('#conn-new');
    await page.fill('#conn-form [name=name]', name);
    await page.fill('#conn-form [name=host]', '127.0.0.1');
    await page.fill('#conn-form [name=port]', port);
    await page.fill('#conn-form [name=user]', 'root');
    await page.fill('#conn-form [name=pass]', 'testpw');
    await page.selectOption('#conn-form [name=role]', role);
    await page.click('#conn-test');
    await page.locator('#conn-test-result .verdict.ok').waitFor({ timeout: 15000 });
    await page.click('#conn-form button[type=submit]');
    await page.locator('#conn-list .item', { hasText: name }).waitFor({ timeout: 10000 });
  }
  await page.waitForTimeout(300); if ((await page.locator('#conn-list .item').count()) !== 2) throw 'koneksi tidak tersimpan 2';
  await shot('01-koneksi');

  step('Koneksi: detail server & rekomendasi upgrade');
  await page.locator('#conn-list .item', { hasText: 'Lama 10.1' }).click();
  await page.click('#conn-detail-btn');
  await page.locator('#conn-detail .life.err').waitFor({ timeout: 20000 });
  const det = await page.locator('#conn-detail').innerText();
  if (!det.includes('KRITIS') || !det.includes('11.4') || !det.includes('legacy')) throw 'detail server 10.1 tidak lengkap: ' + det.slice(0, 400);
  await shot('01c-detail-server');
  await page.locator('#conn-list .item', { hasText: 'Baru 11.4' }).click();
  await page.click('#conn-test');
  await page.locator('#conn-test-result .life.ok').waitFor({ timeout: 15000 });

  step('Koneksi gagal menampilkan petunjuk');
  await page.click('#conn-new');
  await page.fill('#conn-form [name=name]', 'Salah');
  await page.fill('#conn-form [name=host]', '127.0.0.1');
  await page.fill('#conn-form [name=port]', '3399');
  await page.click('#conn-test');
  await page.locator('#conn-test-result .verdict.err').waitFor({ timeout: 15000 });
  const failText = await page.locator('#conn-test-result').innerText();
  if (!/refused|port/i.test(failText)) throw 'petunjuk error koneksi tidak muncul: ' + failText;

  if (process.env.TLS_CA) {
    step('Koneksi TLS: verifikasi sertifikat');
    await page.click('#conn-new');
    await page.fill('#conn-form [name=name]', 'TLS 11.4');
    await page.fill('#conn-form [name=host]', '127.0.0.1');
    await page.fill('#conn-form [name=port]', '3393');
    await page.fill('#conn-form [name=pass]', 'testpw');
    await page.selectOption('#conn-form [name=tls_mode]', 'verify');
    await page.click('#conn-test');
    await page.locator('#conn-test-result .verdict.err').waitFor({ timeout: 15000 });
    if (!(await page.locator('#conn-test-result').innerText()).includes('Verifikasi sertifikat TLS gagal')) throw 'petunjuk TLS tidak muncul';
    await page.fill('#conn-form [name=tls_ca]', process.env.TLS_CA);
    await page.click('#conn-test');
    await page.locator('#conn-test-result .verdict.ok').waitFor({ timeout: 15000 });
    const t = await page.locator('#conn-test-result').innerText();
    if (!/TLSv1\.[23]/.test(t) || !t.includes('sertifikat terverifikasi')) throw 'status TLS tidak tampil: ' + t;
    await shot('01b-tls');
  }

  step('Beranda');
  await page.keyboard.press('Meta+1');
  await page.locator('.step').first().waitFor();
  await shot('02-beranda');

  step('Designer: buat database & tabel baru');
  await page.keyboard.press('Meta+3');
  await pick('ds-conn', 'Baru 11.4');
  await page.locator('#ds-dbs .item').first().waitFor();
  await page.click('#ds-new-db');
  await page.fill('#nd-name', 'ui_test');
  await yes();
  await page.locator('#ds-db-current[data-db="ui_test"]').waitFor({ timeout: 10000 });
  if (await page.locator('#ds-db-pane').isVisible()) throw new Error('daftar database tidak diciutkan setelah database dipilih');
  await page.keyboard.press('Meta+Shift+d');
  await page.locator('#ds-db-filter:focus').waitFor();
  await page.keyboard.press('Escape');
  await page.locator('#ds-db-pane').waitFor({ state: 'hidden' });
  await page.click('#ds-new-table');
  await page.fill('#ds-name', 'produk');
  await page.click('#ds-add-col');
  const nm = page.locator('#ds-cols tr').nth(1).locator('input.nm');
  await nm.fill('nama'); await nm.press('Tab');
  await page.click('#ds-add-col');
  const row3 = page.locator('#ds-cols tr').nth(2);
  await row3.locator('input.nm').fill('harga'); await row3.locator('input.nm').press('Tab');
  await page.locator('#ds-cols tr').nth(2).locator('select[data-f=data_type]').selectOption('DECIMAL');
  await page.locator('#ds-cols tr').nth(2).locator('input[data-f=nullable]').uncheck();
  await page.click('#ds-add-col');
  const row4 = page.locator('#ds-cols tr').nth(3);
  await row4.locator('input.nm').fill('status'); await row4.locator('input.nm').press('Tab');
  await page.locator('#ds-cols tr').nth(3).locator('select[data-f=data_type]').selectOption('ENUM');
  await page.click('#ds-add-ts');
  await shot('03-designer-baru');
  await page.keyboard.press('Meta+s');
  await page.locator('#dialog-body pre').waitFor();
  const sql = await page.locator('#dialog-body pre').innerText();
  console.log(sql);
  if (!sql.includes("`status` ENUM('a','b')") || !sql.includes('`harga` DECIMAL(12,2) NOT NULL')) throw 'SQL create tidak sesuai';
  await shot('04-designer-preview');
  await yes();
  await page.locator('#ds-tables .item.active[data-table="produk"]').waitFor({ timeout: 10000 });

  step('Designer: rename kolom + tambah index + PK, ubah index');
  const nama = page.locator('#ds-cols tr').nth(1).locator('input.nm');
  await nama.fill('nama_produk'); await nama.press('Tab');
  await page.click('.tab[data-tab=idx]');
  await page.click('#ds-add-idx');
  await cpick(page.locator('#ds-idx tr').last().locator('select[data-add=idx]'), 'nama_produk');
  await page.keyboard.press('Meta+s');
  await page.locator('#dialog-body pre').waitFor();
  const sql2 = await page.locator('#dialog-body pre').innerText();
  console.log(sql2);
  if (!sql2.includes('CHANGE COLUMN `nama` `nama_produk`') || !sql2.includes('ADD KEY')) throw 'SQL alter tidak sesuai';
  await yes();
  await saved();
  for (const t of ['fk', 'opt', 'ddl', 'data', 'cols']) { await page.click(`.tab[data-tab=${t}]`); await page.waitForTimeout(400); }
  await page.click('.tab[data-tab=ddl]');
  await page.locator('#ds-ddl').waitFor();
  if (!(await page.locator('#ds-ddl').innerText()).includes('nama_produk')) throw 'DDL tidak memuat kolom baru';
  await shot('05-designer-ddl');

  step('Designer: hapus kolom berisiko butuh konfirmasi');
  await page.click('.tab[data-tab=cols]');
  await page.locator('#ds-cols tr').nth(3).locator('[data-a=del]').click();
  await page.keyboard.press('Meta+s');
  await page.locator('#dialog-ack-wrap').waitFor({ state: 'visible' });
  if (!(await page.locator('#dialog-yes').isDisabled())) throw 'tombol harus nonaktif sebelum konfirmasi';
  await page.check('#dialog-ack');
  await yes();
  await saved();

  step('Designer: edit tab Data dalam transaksi (Rollback lalu Commit)');
  await page.click('.tab[data-tab=data]');
  await page.locator('#dg-tx-begin').waitFor();
  const colIdx = (name) => page.$$eval('th[data-sort]', (ths, n) => ths.findIndex((t) => t.dataset.sort === n), name);
  const cNama = await colIdx('nama_produk'), cHarga = await colIdx('harga');
  if (cNama < 0 || cHarga < 0) throw 'kolom tab Data tidak ditemukan';
  const editNew = async (c, v) => {
    await page.locator(`#dg-body td.ce[data-dn="0"][data-dc="${c}"]`).dblclick();
    const inp = page.locator('#dg-body .cell-ed input');
    await inp.fill(v);
    await inp.press('Enter');
    await page.locator('#dg-body .cell-ed').waitFor({ state: 'detached' });
  };
  const addRowInTx = async (nama) => {
    await page.click('#dg-tx-begin');
    await page.locator('#dg-tx-banner').waitFor();
    await page.click('#dg-add');
    await editNew(cNama, nama);
    await editNew(cHarga, '1500');
    await page.click('#dg-save');
    await page.locator('#dialog-body pre').waitFor();
    if (!(await page.locator('#dialog-body pre').innerText()).includes('INSERT')) throw 'pratinjau INSERT tab Data tidak muncul';
    await yes();
    // Banner baru menghitung perubahan setelah grid_apply selesai dan data dimuat ulang dari sesi transaksi.
    await page.locator('#dg-tx-banner', { hasText: 'belum di-Commit' }).waitFor({ timeout: 10000 });
    await page.locator('#dg-body tr:not(.radd) td', { hasText: nama }).first().waitFor({ timeout: 10000 });
  };
  // Rollback: baris yang diterapkan ke transaksi hilang lagi.
  await addRowInTx('Sementara');
  await shot('05b-data-transaksi');
  await page.click('#dg-tx-rollback');
  await yes();
  await page.locator('#dg-tx-banner').waitFor({ state: 'detached' });
  if (await page.locator('#dg-body td', { hasText: 'Sementara' }).count()) throw 'Rollback tab Data tidak membatalkan baris baru';
  // Commit: baris tetap ada setelah tab dimuat ulang dari server.
  await addRowInTx('Permanen');
  await page.click('#dg-tx-commit');
  await page.locator('#dg-tx-banner').waitFor({ state: 'detached' });
  await page.click('.tab[data-tab=cols]');
  await page.click('.tab[data-tab=data]');
  await page.locator('#dg-body td', { hasText: 'Permanen' }).first().waitFor({ timeout: 10000 });
  await page.click('.tab[data-tab=cols]');

  step('Designer: buka tabel lama (10.1) & tab-tab');
  await pick('ds-conn', 'Lama 10.1');
  await pickDb('legacy');
  await page.locator('#ds-tables [data-table="pelanggan"]').click();
  await page.locator('#ds-cols').waitFor();
  await page.click('.tab[data-tab=data]');
  await page.locator('#ds-next').waitFor();
  await shot('06-designer-data');


  step('Designer: View & Fungsi');
  await page.keyboard.press('Meta+3');
  await pick('ds-conn', 'Baru 11.4');
  await pickDb('ui_test');
  await page.click('#ds-kind [data-kind=VIEW]');
  await page.click('#ds-new-table');
  const ta = page.locator('#obj-body textarea');
  await ta.fill('CREATE VIEW `v_produk` AS\nSELECT id, nama_produk FROM produk');
  await page.click('#obj-save');
  await page.locator('#ds-tables [data-obj="v_produk"]').waitFor({ timeout: 10000 });
  // definisi salah ditolak, view lama tetap ada
  await page.locator('#obj-body textarea').fill('CREATE VIEW `v_produk` AS\nSELECT kolom_tidak_ada FROM produk');
  await page.keyboard.press('Meta+s');
  await page.locator('#obj-msg .callout.err').waitFor({ timeout: 10000 });
  await shot('13-view-error');
  await page.click('#ds-kind [data-kind=FUNCTION]');
  await page.click('#ds-new-table');
  await page.locator('#dialog-yes').click({ timeout: 2000 }).catch(() => {}); // buang perubahan view
  await page.locator('#obj-body textarea').waitFor();
  await page.click('#obj-save');
  await page.locator('#ds-tables [data-obj="fn_baru"]').waitFor({ timeout: 10000 });
  await shot('14-fungsi');
  // Jalankan & pratinjau: isi parameter, jalankan (baca saja), hasil tampil.
  await page.click('#obj-tab-run');
  await page.locator('[data-rt-arg="0"]').fill('21');
  await page.click('#rt-run');
  await page.locator('#rt-out .data-table').waitFor({ timeout: 15000 });
  const rtText = await page.locator('#rt-out').innerText();
  if (!rtText.includes('42')) throw 'hasil fn_baru(21) bukan 42: ' + rtText;
  await shot('14b-fungsi-jalankan');

  step('SQL Query: baca saja, transaksi + rollback, simpan, riwayat');
  await page.click('#obj-query');
  await page.locator('#q-results .res-meta').first().waitFor({ timeout: 15000 });
  const fnRes = await page.locator('#q-res-panel').innerText();
  if (!fnRes.includes('fn_baru')) console.log('(hasil fungsi tanpa argumen bisa error — wajar)');
  await page.keyboard.press('Meta+4');
  await pick('q-conn', 'Lama 10.1');
  await pick('q-db', 'legacy');
  await page.selectOption('#q-mode', 'read');
  const ed = page.locator('#q-editor .q-ed:not([hidden]) textarea');   // editor tab aktif
  await ed.fill('SELECT id, nama_depan FROM pelanggan ORDER BY id LIMIT 5;\nSHOW TABLES;');
  await ed.press('Meta+Enter');
  await page.locator('#q-res-panel table').waitFor({ timeout: 15000 });
  await shot('15-query-baca');
  // Tabel MyISAM: konfirmasi harus memperingatkan bahwa Rollback tidak bisa membatalkan, lalu batal.
  await ed.fill('DELETE FROM pelanggan WHERE id = 1;');
  await ed.press('Meta+Enter');
  await page.locator('#q-results .callout.warn').waitFor({ timeout: 10000 });   // diblokir mode baca
  await page.click('#q-to-tx');
  await ed.press('Meta+Enter');
  await page.locator('#dialog-body').getByText('Rollback TIDAK bisa').waitFor({ timeout: 10000 });
  await shot('16-query-myisam');
  await page.click('#dialog-no');
  // Tabel InnoDB: DELETE tanpa WHERE dalam transaksi lalu Rollback memulihkan data.
  await ed.fill('DELETE FROM alamat;');
  await ed.press('Meta+Enter');
  await page.locator('#dialog-ack-wrap').waitFor({ state: 'visible' });       // DELETE tanpa WHERE → konfirmasi
  await page.check('#dialog-ack');
  await yes();
  await page.locator('#q-tx').waitFor({ state: 'visible', timeout: 15000 });
  await page.click('#q-rollback');
  await page.locator('#q-tx').waitFor({ state: 'hidden', timeout: 10000 });
  await page.selectOption('#q-mode', 'read');
  await ed.fill('SELECT COUNT(*) AS jumlah FROM alamat');
  await ed.press('Meta+Enter');
  await page.locator('#q-res-panel table').waitFor({ timeout: 15000 });
  const cnt = await page.locator('#q-res-panel tbody tr td').nth(1).innerText();
  console.log('Jumlah setelah rollback:', cnt);
  if (cnt === '0') throw 'ROLLBACK tidak bekerja';
  await ed.press('Meta+s');
  await page.fill('#qs-name', 'Hitung pelanggan');
  await page.keyboard.press('Enter');
  await page.locator('#q-list [data-qid]').first().waitFor({ timeout: 10000 });
  await page.click('#q-side-tabs [data-qside=history]');
  await page.locator('#q-list [data-hist]').first().waitFor({ timeout: 10000 });
  await shot('17-query-riwayat');


  step('SQL Query: edit data langsung di grid (ubah, tambah, hapus baris)');
  await page.selectOption('#q-mode', 'read');
  await ed.fill('SELECT * FROM alamat ORDER BY id');
  await ed.press('Meta+Enter');
  await page.locator('#g-edit').waitFor({ timeout: 15000 });
  await page.click('#g-edit');
  const cell = page.locator('#g-body td[data-r="0"][data-c="2"]');           // kolom jalan, baris 1
  await cell.dblclick();
  await page.locator('#g-body .cell-ed input').fill('Jl. Sudirman No. 1');
  await page.keyboard.press('Enter');
  await page.click('#g-add');
  const nr = (c) => page.locator(`#g-body td[data-n="0"][data-c="${c}"]`);
  await nr(0).dblclick(); await page.locator('#g-body .cell-ed input').fill('99'); await page.keyboard.press('Tab');
  await page.locator('#g-body .cell-ed input').fill('2'); await page.keyboard.press('Tab');
  await page.locator('#g-body .cell-ed input').fill('Jl. Baru'); await page.keyboard.press('Enter');
  await page.locator('#g-body [data-gdel="2"]').click();                         // tandai hapus baris ke-3
  await shot('18-grid-edit');
  await page.click('#g-save');
  await page.locator('#dialog-body pre').waitFor();
  const gsql = await page.locator('#dialog-body pre').innerText();
  console.log(gsql);
  if (!/UPDATE .*alamat.* SET `jalan` = 'Jl. Sudirman No. 1'/.test(gsql) || !gsql.includes('INSERT INTO') || !gsql.includes('DELETE FROM')) throw 'SQL grid tidak sesuai';
  await page.check('#dialog-ack');
  await yes();
  await page.locator('.toast.ok', { hasText: 'perubahan tersimpan' }).waitFor({ timeout: 15000 });
  await page.waitForFunction(() => { const t = document.getElementById('g-body')?.innerText || ''; return t.includes('Jl. Baru') && !t.includes('Jl. Thamrin'); }, null, { timeout: 15000 });
  const gridTxt = await page.locator('#g-body').innerText();
  if (!gridTxt.includes('Jl. Sudirman No. 1') || !gridTxt.includes('Jl. Baru') || gridTxt.includes('Jl. Thamrin')) throw 'grid tidak termuat ulang dengan data baru: ' + gridTxt;
  await shot('19-grid-tersimpan');
  await page.click('#g-done');

  step('SQL Query: edit hasil JOIN (pilih satu tabel)');
  // kota 2 dipakai alamat 2 & 99; baris pertama (kota 1) sengaja tanpa pasangan.
  await ed.fill('SELECT a.id, a.jalan, k.id AS kid, k.nama FROM alamat a LEFT JOIN kota k ON k.id = a.kota_id AND k.id = 2 ORDER BY a.id');
  await ed.press('Meta+Enter');
  await page.locator('#g-src').waitFor({ state: 'attached', timeout: 15000 });
  await page.click('#g-edit');
  const jc = (r, c) => page.locator(`#g-body td[data-qr="${r}"][data-qc="${c}"]`);
  const isOpen = async (r, c) => (await jc(r, c).getAttribute('class')).split(' ').includes('ce');
  if (!(await isOpen(0, 1)) || await isOpen(1, 3)) throw 'pilihan awal harus tabel alamat saja';
  if (await page.locator('#g-add, [data-gdel]').count()) throw 'tambah/hapus baris tidak boleh ada pada hasil JOIN';
  await page.selectOption('#g-src', '1');
  await page.waitForFunction(() => document.querySelector('#g-body td[data-qr="1"][data-qc="3"]')?.classList.contains('ce'), null, { timeout: 5000 });
  if (await isOpen(1, 1) || await isOpen(0, 3)) throw 'kolom alamat / baris tanpa pasangan harus terkunci saat mengedit kota';
  if (await jc(1, 1).evaluate((td) => getComputedStyle(td).display) !== 'table-cell') throw 'sel terkunci merusak tata letak tabel';
  const setKota = async (v) => {
    await jc(1, 3).dblclick();
    await page.locator('#g-body .cell-ed input').fill(v);
    await page.keyboard.press('Enter');
    if ((await jc(2, 3).innerText()).trim() !== v) throw 'baris lain dengan kota yang sama tidak ikut berubah';
    if (!/\b1 baris berubah/.test(await page.locator('#q-res-panel .grid-bar').innerText())) throw 'satu baris kota harus dihitung sekali';
    await page.click('#g-save');
    await page.locator('#dialog-body pre').waitFor();
    const sql = await page.locator('#dialog-body pre').innerText();
    if ((sql.match(/UPDATE/g) || []).length !== 1 || !/UPDATE .*`kota` SET `nama` = /.test(sql)) throw 'harus tepat satu UPDATE ke kota: ' + sql;
    await shot('19c-grid-join');
    await yes();
    await page.waitForFunction((x) => !document.querySelector('#g-body td.chg') && document.querySelector('#g-body td[data-qr="2"][data-qc="3"]')?.innerText.trim() === x, v, { timeout: 15000 });
    if (await page.inputValue('#g-src') !== '1') throw 'tabel pilihan harus tetap setelah dimuat ulang';
  };
  await setKota('Surabaya Baru');
  await setKota('Surabaya');
  await page.click('#g-done');
  // Kunci kota tidak di-SELECT: alasannya tampil, alamat tetap bisa diedit.
  await ed.fill('SELECT a.id, k.nama FROM alamat a JOIN kota k ON k.id = a.kota_id');
  await ed.press('Meta+Enter');
  await page.locator('#q-res-panel .grid-bar').getByText('kolom kunci').waitFor({ timeout: 15000 });

  step('SQL Query: multi tab (sesi, mode & hasil terpisah)');
  await page.keyboard.press('Meta+t');
  await page.locator('#q-tabs .q-tab').nth(1).waitFor({ timeout: 5000 });
  if ((await page.locator('#q-tabs .q-tab.active').innerText()).trim() === '') throw 'tab baru tidak aktif';
  if (await page.inputValue('#q-mode') !== 'read') throw 'tab baru harus mulai di mode baca';
  await ed.fill('SELECT 42 AS jawaban');
  await ed.press('Meta+Enter');
  await page.locator('#q-res-panel table').getByText('jawaban').waitFor({ timeout: 15000 });
  await shot('19b-query-multi-tab');
  await page.locator('#q-tabs .q-tab').first().click();
  await page.locator('#q-res-panel .grid-bar').getByText('kolom kunci').waitFor({ timeout: 5000 });   // hasil tab 1 tetap ada
  if (!(await ed.inputValue()).includes('JOIN')) throw 'isi editor tab 1 hilang';
  await page.locator('#q-tabs .q-tab').nth(1).locator('[data-qclose]').click();
  await yes();                                                                  // query belum disimpan → konfirmasi
  await page.waitForFunction(() => document.querySelectorAll('#q-tabs .q-tab').length === 1, null, { timeout: 5000 });
  // Penomoran memakai nomor kosong terkecil + ganti nama tab
  const firstLbl = (await page.locator('#q-tabs .q-tab .lbl').first().innerText()).trim();
  await page.keyboard.press('Meta+t');
  await page.locator('#q-tabs .q-tab').nth(1).waitFor({ timeout: 5000 });
  await page.locator('#q-tabs .q-tab').nth(1).locator('[data-qclose]').click();
  await page.waitForFunction(() => document.querySelectorAll('#q-tabs .q-tab').length === 1, null, { timeout: 5000 });
  await page.keyboard.press('Meta+t');
  await page.locator('#q-tabs .q-tab').nth(1).waitFor({ timeout: 5000 });
  if ((await page.locator('#q-tabs .q-tab .lbl').nth(1).innerText()).trim() !== 'Query 2') throw 'nomor tab tidak dipakai ulang';
  await page.locator('#q-tabs .q-tab').nth(1).dblclick();
  await page.fill('#qr-name', 'Laporan stok');
  await yes();
  await page.locator('#q-tabs .q-tab .lbl', { hasText: 'Laporan stok' }).waitFor({ timeout: 5000 });
  await page.locator('#q-tabs .q-tab').nth(1).locator('[data-qclose]').click();
  await page.waitForFunction(() => document.querySelectorAll('#q-tabs .q-tab').length === 1, null, { timeout: 5000 });
  if ((await page.locator('#q-tabs .q-tab .lbl').first().innerText()).trim() !== firstLbl) throw 'tab pertama berubah';

  step('SQL Query: halaman hasil (Berikutnya/Sebelumnya)');
  await page.selectOption('#q-max', '100');
  await ed.fill('SELECT seq FROM seq_1_to_250');
  await ed.press('Meta+Enter');
  await page.locator('#q-next:not([disabled])').waitFor({ timeout: 15000 });
  if ((await page.locator('#g-body tr').count()) !== 100) throw 'halaman 1 harus 100 baris';
  await page.click('#q-next');
  await page.waitForFunction(() => document.querySelector('#g-body tr .rn')?.textContent.trim() === '101', null, { timeout: 5000 });
  await page.click('#q-next');
  await page.waitForFunction(() => document.querySelectorAll('#g-body tr').length === 50, null, { timeout: 5000 });
  if (!(await page.locator('#q-next').isDisabled())) throw 'halaman terakhir: Berikutnya harus nonaktif';
  await page.click('#q-prev');
  await page.waitForFunction(() => document.querySelector('#g-body tr .rn')?.textContent.trim() === '101', null, { timeout: 5000 });
  await page.selectOption('#q-max', '1000');

  step('SQL Query: saran saat mengetik (tabel & kolom)');
  await ed.fill('');
  await ed.pressSequentially('SELECT * FROM alam');
  await page.locator('.sqled-ac:not([hidden]) .ac-item', { hasText: 'alamat' }).first().waitFor({ timeout: 10000 });
  await page.keyboard.press('Enter');
  if (!(await ed.inputValue()).endsWith('FROM alamat')) throw 'saran tabel tidak dimasukkan: ' + (await ed.inputValue());
  await ed.pressSequentially(' a WHERE a.');
  await page.locator('.sqled-ac:not([hidden]) .ac-item', { hasText: 'jalan' }).waitFor({ timeout: 10000 });
  await shot('19c-query-saran');
  await page.keyboard.press('Escape');
  await page.locator('.sqled-ac').waitFor({ state: 'hidden', timeout: 5000 });

  step('Kunci aplikasi: password, kunci, tolak salah, buka');
  await page.keyboard.press('Meta+,');
  await page.locator('#set-method').waitFor();
  await page.click('#set-pw');
  await page.fill('#ap-new', 'rahasia-123');
  await page.fill('#ap-new2', 'rahasia-123');
  await yes();
  await page.locator('#set-pw-status .badge.ok').waitFor({ timeout: 10000 });
  await page.check('#set-lock-enabled');
  await page.locator('#lock-now:not([hidden])').waitFor({ timeout: 10000 });
  await shot('20-pengaturan');
  await page.keyboard.press('Control+Meta+l');
  await page.locator('#lock:not([hidden])').waitFor({ timeout: 10000 });
  const blocked = await page.evaluate(() => window.__TAURI__.core.invoke('call', { cmd: 'list_connections', args: {} }).then(() => 'LOLOS', (e) => String(e)));
  if (!blocked.startsWith('LOCKED')) throw 'backend harus menolak perintah saat terkunci: ' + blocked;
  await page.fill('#lock-pw', 'salah-sekali');
  await page.keyboard.press('Enter');
  await page.locator('#lock-msg', { hasText: 'Password salah' }).waitFor({ timeout: 10000 });
  await shot('21-terkunci');
  await page.fill('#lock-pw', 'rahasia-123');
  await page.keyboard.press('Enter');
  await page.locator('#lock').waitFor({ state: 'hidden', timeout: 10000 });
  await page.uncheck('#set-lock-enabled');
  await page.fill('#ap-cur', 'rahasia-123');
  await yes();
  await page.locator('#lock-now').waitFor({ state: 'hidden', timeout: 10000 });
  await page.keyboard.press('Meta+4');

  step('SQL Query: auto-commit membuat tabel tujuan untuk transfer');
  await pick('q-conn', 'Baru 11.4');
  await pick('q-db', 'app');
  await page.selectOption('#q-mode', 'auto');
  await ed.fill("DROP TABLE IF EXISTS customer;\nCREATE TABLE customer (\n  id INT PRIMARY KEY,\n  full_name VARCHAR(61) NOT NULL,\n  joined DATE NULL,\n  balance DECIMAL(12,2) NOT NULL,\n  code INT NULL,\n  note TEXT NULL,\n  source VARCHAR(20) NOT NULL\n) ENGINE=InnoDB;");
  await ed.press('Meta+Shift+Enter');
  await page.locator('#dialog-ack-wrap').waitFor({ state: 'visible' });
  await page.check('#dialog-ack');
  await yes();
  await page.locator('#q-results .badge.ok').first().waitFor({ timeout: 15000 });
  await page.selectOption('#q-mode', 'read');

  step('Diagram ERD: tabel, relasi FK, sorot, opsi tampilan, export SVG');
  await page.click('#nav-alat .nav-parent');
  await page.locator('#nav-alat-menu [data-view=erd]').click();
  await pick('erd-conn', 'Lama 10.1');
  await pick('erd-db', 'legacy');
  await page.locator('#erd-svg .erd-table[data-t="kota"]').waitFor({ timeout: 15000 });
  if (!(await page.locator('#erd-svg .erd-edge[data-a="alamat"][data-b="kota"]').count())) throw 'relasi alamat → kota tidak tergambar';
  if (!(await page.locator('#erd-status').innerText()).match(/relasi|relations/)) throw 'status ERD kosong';
  await page.locator('#erd-svg .erd-table[data-t="kota"] rect').first().click();
  if (!(await page.locator('#erd-svg .erd-table[data-t="kota"]').getAttribute('class')).includes('sel')) throw 'tabel kota tidak terpilih';
  if ((await page.locator('#erd-svg .erd-table[data-t="alamat"]').getAttribute('class')).includes('dim')) throw 'tetangga kota ikut diredupkan';
  if (!(await page.locator('#erd-svg .erd-table[data-t="pelanggan"]').getAttribute('class')).includes('dim')) throw 'tabel tanpa relasi tidak diredupkan';
  await shot('06b-erd');
  if (!(await page.locator('#erd-svg .erd-table[data-t="alamat"]').textContent()).includes('jalan')) throw 'kolom alamat.jalan tidak tampil';
  await page.check('#erd-keys');
  if ((await page.locator('#erd-svg .erd-table[data-t="alamat"]').textContent()).includes('jalan')) throw '"Hanya kolom kunci" masih menampilkan alamat.jalan';
  await page.uncheck('#erd-keys');
  if (await page.locator('#erd-views').isChecked()) await page.uncheck('#erd-views');
  if (await page.locator('#erd-svg .erd-table[data-t="v_alamat"]').count()) throw 'view masih tampil saat "Tampilkan view" mati';
  await page.check('#erd-views');
  await page.locator('#erd-svg .erd-table[data-t="v_alamat"]').waitFor();
  const erdFile = require('path').join(require('os').tmpdir(), 'ads_e2e_erd.svg');
  const erdOut = await page.evaluate((path) => api('erd_export_svg', { spec: { path, svg: erdExportSvg(), overwrite: true } }), erdFile);
  const erdSvg = require('fs').readFileSync(erdOut.path, 'utf8');
  if (!erdSvg.includes('<svg') || !erdSvg.includes('kota') || erdSvg.includes('var(--')) throw 'file SVG ERD tidak lengkap / masih memakai variabel CSS';

  step('Audit');
  await page.keyboard.press('Meta+5');
  await pick('audit-src', 'Lama 10.1');
  await pick('audit-tgt', 'Baru 11.4');
  await page.locator('#audit-dbs .cl-item').first().waitFor();
  await page.fill('#audit-dbs .cl-head input', 'legacy');
  await page.click('#audit-dbs [data-a=all]');
  await page.click('#audit-run');
  await page.locator('#audit-result .verdict').waitFor({ timeout: 30000 });
  await shot('07-audit');

  step('Clone');
  await page.keyboard.press('Meta+6');
  await pick('clone-src', 'Lama 10.1');
  await pick('clone-src-db', 'legacy');
  await page.locator('#clone-tables .cl-item').first().waitFor();
  await page.fill('#clone-tgt-db', 'legacy_ui');
  await pick('clone-tgt', 'Baru 11.4');
  await page.click('#clone-run');
  await yes();
  await page.locator('#clone-result .verdict').waitFor({ timeout: 60000 });
  const cloneTxt = await page.locator('#clone-result .verdict').innerText();
  console.log(cloneTxt);
  if (!(await page.locator('#clone-result').innerText()).includes('trg_kota')) throw 'objek program tidak tampil di hasil clone';
  await shot('08-clone');

  // Database `legacy_b` disiapkan oleh integration test it_merge_with_prefix (berisi tabel `kota` juga).
  step('Gabung database dengan prefix');
  await page.click('#nav-migrasi .nav-parent');
  await page.locator('#nav-migrasi-menu [data-view=merge]').click();
  await pick('merge-src', 'Lama 10.1');
  await page.locator('#merge-dbs .merge-row[data-db="legacy_b"]').waitFor();
  await page.locator('#merge-dbs .merge-row[data-db="legacy"] input[type=checkbox]').check();
  await page.locator('#merge-dbs .merge-row[data-db="legacy_b"] input[type=checkbox]').check();
  // Saran otomatis: `legacy` = induk (tanpa prefix), `legacy_b` → `b_`.
  const pfx = async (db) => page.locator(`#merge-dbs .merge-row[data-db="${db}"] input.merge-prefix`).inputValue();
  if ((await pfx('legacy')) !== '' || (await pfx('legacy_b')) !== 'b_') throw `saran prefix salah: "${await pfx('legacy')}" / "${await pfx('legacy_b')}"`;
  await page.fill('#merge-tgt-db', 'merged_ui');
  await pick('merge-tgt', 'Baru 11.4');
  // Prefix dikosongkan → `kota` bentrok, pratinjau menolak.
  await page.fill('#merge-dbs .merge-row[data-db="legacy_b"] input.merge-prefix', '');
  await page.click('#merge-preview');
  await page.locator('#merge-plan .verdict.err').waitFor({ timeout: 15000 });
  if (!(await page.locator('#merge-plan').innerText()).includes('BENTROK')) throw 'bentrok nama tidak ditampilkan';
  await page.fill('#merge-dbs .merge-row[data-db="legacy_b"] input.merge-prefix', 'b_');
  await page.click('#merge-preview');
  await page.locator('#merge-plan .verdict.ok').waitFor({ timeout: 15000 });
  await shot('08b-merge-plan');
  await page.click('#merge-run');
  await yes();
  await page.locator('#merge-result .verdict').waitFor({ timeout: 60000 });
  const mergeTxt = await page.locator('#merge-result').innerText();
  console.log(await page.locator('#merge-result .verdict').innerText());
  for (const n of ['b_kota', 'b_catatan', 'dari legacy_b.kota']) if (!mergeTxt.includes(n)) throw `hasil gabung tidak memuat ${n}`;
  await shot('08c-merge');

  step('Export database ke file lalu import ke server lain');
  const dumpFile = require('path').join(require('os').tmpdir(), 'ads_e2e_legacy.sql.gz');
  try { require('fs').unlinkSync(dumpFile); } catch (_) {}
  await page.click('#nav-migrasi .nav-parent');
  await page.locator('#nav-migrasi-menu [data-view=dump]').click();
  await page.click('#dump-mode [data-mode=export]');
  await pick('dump-ex-conn', 'Lama 10.1');
  await pick('dump-ex-db', 'legacy');
  await page.locator('#dump-ex-tables .cl-item').first().waitFor();
  if (!(await page.inputValue('#dump-ex-path')).includes('legacy_')) throw 'saran nama file export tidak terisi';
  await page.check('#dump-ex-gz');
  if (!(await page.inputValue('#dump-ex-path')).endsWith('.sql.gz')) throw 'ekstensi .sql.gz tidak mengikuti opsi gzip';
  await page.fill('#dump-ex-path', dumpFile);
  await page.click('#dump-ex-run');
  await page.locator('#dump-ex-result .verdict.ok').waitFor({ timeout: 60000 });
  console.log(await page.locator('#dump-ex-result .verdict').innerText());
  // Export kedua ke file yang sama: wajib konfirmasi timpa.
  await page.click('#dump-ex-run');
  await page.locator('#dialog-title', { hasText: 'Timpa file' }).waitFor();
  await page.click('#dialog-no');
  await shot('08d-export');
  await page.click('#dump-mode [data-mode=import]');
  await page.fill('#dump-im-path', dumpFile);
  await pick('dump-im-conn', 'Baru 11.4');
  const dumpDb = 'dump_ui_' + Date.now();
  await page.fill('#dump-im-db', dumpDb);
  await page.click('#dump-im-preview');
  await page.locator('#dump-im-plan .stats').waitFor({ timeout: 30000 });
  if (!(await page.locator('#dump-im-plan').innerText()).includes('checksum tersedia')) throw 'pratinjau tidak mengenali checksum di file export';
  await page.click('#dump-im-run');
  await yes();
  await page.locator('#dump-im-result .verdict').waitFor({ timeout: 60000 });
  const dumpTxt = await page.locator('#dump-im-result').innerText();
  console.log(await page.locator('#dump-im-result .verdict').innerText());
  if (!(await page.locator('#dump-im-result .verdict.ok').count())) throw 'import gagal: ' + dumpTxt.slice(0, 400);
  const vm = dumpTxt.match(/Verifikasi: (\d+) dari (\d+) tabel identik/);
  if (!vm || vm[1] !== vm[2] || vm[1] === '0' || dumpTxt.includes('TIDAK COCOK')) throw 'tidak semua tabel terverifikasi identik';
  await shot('08e-import');

  step('Data Transfer: banyak tabel sekaligus');
  await page.evaluate(async () => {
    const id = conns.find((c) => c.name === 'Baru 11.4').id;
    const sql = `DROP DATABASE IF EXISTS multi_ui; CREATE DATABASE multi_ui; CREATE TABLE multi_ui.kota (id INT PRIMARY KEY, nama VARCHAR(50) NOT NULL) ENGINE=InnoDB;
      CREATE TABLE multi_ui.alamat (id INT PRIMARY KEY, kota_id INT NOT NULL, jalan VARCHAR(100), FOREIGN KEY (kota_id) REFERENCES multi_ui.kota (id) ON DELETE CASCADE) ENGINE=InnoDB`;
    await api('query_run', { spec: { session: 'e2e-multi', conn_id: id, db: '', sql, mode: 'auto', max_rows: 10, confirmed: true } });
    delete cache.dbs[id];
    await go('multi');
  });
  await pick('dt-src', 'Lama 10.1');
  await pick('dt-src-db', 'legacy');
  await pick('dt-tgt', 'Baru 11.4');
  await pick('dt-tgt-db', 'multi_ui');
  const dtRow = (n) => page.locator(`#dt-rows tr[data-name="${n}"]`);
  await dtRow('kota').waitFor();
  if (!(await dtRow('kota').locator('[data-k=on]').isChecked())) throw 'tabel yang cocok harus tercentang';
  if (await dtRow('pelanggan').locator('[data-k=on]').isChecked()) throw 'tabel tanpa pasangan tidak boleh tercentang';
  await page.click('#dt-preflight');
  await page.locator('#dt-result .verdict.ok, #dt-result .verdict.warn').waitFor({ timeout: 30000 });
  await shot('10z-data-transfer-validasi');
  await page.click('#dt-run');
  await yes();
  await page.locator('#dt-result .stats').waitFor({ timeout: 30000 });
  const dtTxt = await page.locator('#dt-result').innerText();
  if (!dtTxt.includes('SELESAI') || dtTxt.indexOf('legacy.kota') > dtTxt.indexOf('legacy.alamat')) throw 'data transfer gagal / urutan salah: ' + dtTxt.slice(0, 500);
  if (!(await page.locator('#dt-run').isDisabled())) throw 'tombol transfer harus nonaktif setelah dijalankan';
  // Mengosongkan induk yang masih dirujuk tabel anak ditolak saat validasi.
  await dtRow('alamat').locator('[data-k=on]').uncheck();
  await dtRow('kota').locator('[data-k=action]').selectOption('empty');
  await page.click('#dt-preflight');
  await page.locator('#dt-result .verdict.err').waitFor({ timeout: 30000 });
  if (!(await page.locator('#dt-run').isDisabled())) throw 'transfer harus terblokir';
  // Editor kolom.
  await dtRow('kota').locator('[data-k=cols]').click();
  await page.locator('#dialog-body [data-dt-col="1"]').selectOption('');
  await yes();
  if (!(await dtRow('kota').innerText()).includes('1/2')) throw 'perubahan kolom tidak diterapkan';
  await shot('10z-data-transfer');

  step('Transfer kustom multi-kolom');
  await page.keyboard.press('Meta+7');
  await pick('tr-src', 'Lama 10.1');
  await pick('tr-src-db', 'legacy');
  await pick('tr-src-table', 'pelanggan');
  await pick('tr-tgt', 'Baru 11.4');
  await pick('tr-tgt-db', 'app');
  await pick('tr-tgt-table', 'customer');
  await page.locator('#tr-mapping tr').first().waitFor();
  const row = (n) => page.locator(`#tr-mapping tr[data-name="${n}"]`);
  await row('full_name').locator('select[data-k=mode]').selectOption('concat');
  await cpick(row('full_name').locator('select[data-k=add]'), 'nama_depan');
  await cpick(row('full_name').locator('select[data-k=add]'), 'nama_belakang');
  await row('joined').locator('select[data-k=mode]').selectOption('column');
  await cpick(row('joined').locator('select[data-k=src1]'), 'tgl_daftar');
  await row('balance').locator('select[data-k=mode]').selectOption('column');
  await cpick(row('balance').locator('select[data-k=src1]'), 'saldo');
  await row('source').locator('select[data-k=mode]').selectOption('constant');
  await row('source').locator('input[data-k=const]').fill('ui-test');
  await row('source').locator('input[data-k=const]').press('Tab');
  await page.check('#tr-truncate');
  await page.click('#tr-preview');
  await page.locator('#tr-result .verdict').waitFor({ timeout: 30000 });
  const pre = await page.locator('#tr-result .verdict').innerText();
  console.log('Preflight:', pre);
  await shot('09-transfer-preflight');
  if (await page.locator('#tr-run').isDisabled()) {
    // tanggal 0000 belum ditangani -> tambahkan transformasi lalu validasi ulang
    await row('joined').locator('details summary').click();
    await row('joined').locator('input[value=zero_date_null]').check();
    await page.click('#tr-preview');
    await page.waitForTimeout(500);
    await page.locator('#tr-result .verdict').waitFor({ timeout: 30000 });
  }
  if (await page.locator('#tr-run').isDisabled()) throw 'validasi tetap gagal: ' + (await page.locator('#tr-result').innerText()).slice(0, 800);
  await page.click('#tr-run');
  await page.check('#dialog-ack');
  await yes();
  await page.locator('#tr-result .stats').waitFor({ timeout: 60000 });
  const verdict = await page.locator('#tr-result .verdict .big').first().innerText();
  console.log('Transfer:', verdict);
  if (!/Terverifikasi|Cocok/i.test(verdict)) throw 'transfer tidak terverifikasi: ' + verdict;
  await shot('10-transfer-hasil');

  // Tabel legacy.alamat_lama & app.kotas/app.alamats disiapkan integration test it_transfer_lookup.
  step('Transfer kustom: lookup teks → id');
  await page.uncheck('#tr-truncate');
  await pick('tr-src-table', 'alamat_lama');
  await pick('tr-tgt-table', 'alamats');
  await row('kota_id').waitFor();
  await row('kota_id').locator('select[data-k=mode]').selectOption('lookup');
  // Saran gaya Laravel: kota_id → tabel kotas di DB tujuan, kolom asal `kota`.
  const lkTable = await row('kota_id').locator('select[data-k=lk-table]').inputValue();
  if (lkTable !== 'kotas') throw `saran tabel lookup salah: ${lkTable}`;
  // (innerText chip menyisipkan baris baru antar elemen flex, jadi cek lewat locator)
  if ((await row('kota_id').locator('.lk .chip').filter({ hasText: /\bkota\b/ }).count()) !== 1) throw 'saran kolom asal lookup tidak terisi';
  await row('kota_id').locator('select[data-k=lk-mcol] option[value=nama]').waitFor({ state: 'attached' });
  await cpick(row('kota_id').locator('select[data-k=lk-mcol]'), 'nama');
  await page.click('#tr-preview');
  await page.locator('#tr-result .verdict').waitFor({ timeout: 30000 });
  // Default "blokir": 'Bogor' tidak ada di kotas.
  if (!(await page.locator('#tr-run').isDisabled())) throw 'nilai lookup yang tidak ketemu harus memblokir';
  if (!(await page.locator('#tr-result').innerText()).toLowerCase().includes('bogor')) throw 'contoh nilai tidak ketemu tidak ditampilkan';
  await row('kota_id').locator('select[data-k=lk-missing]').selectOption('null');
  await page.click('#tr-preview');
  await page.waitForTimeout(500);
  await page.locator('#tr-result .verdict').waitFor({ timeout: 30000 });
  if (await page.locator('#tr-run').isDisabled()) throw 'validasi lookup gagal: ' + (await page.locator('#tr-result').innerText()).slice(0, 800);
  await shot('10b-transfer-lookup-preflight');
  await page.click('#tr-run');
  await yes();
  await page.locator('#tr-result .stats').waitFor({ timeout: 60000 });
  const lkVerdict = await page.locator('#tr-result .verdict .big').first().innerText();
  console.log('Transfer lookup:', lkVerdict);
  if (!/Terverifikasi/i.test(lkVerdict)) throw 'transfer lookup tidak terverifikasi: ' + lkVerdict;
  await shot('10c-transfer-lookup');

  // legacy.peg_lama & app.pegawai2 disiapkan integration test (seed_valuemap).
  step('Transfer kustom: ganti nilai (kode → nilai)');
  await pick('tr-src-table', 'peg_lama');
  await pick('tr-tgt-table', 'pegawai2');
  await row('religion').waitFor();
  await row('religion').locator('select[data-k=mode]').selectOption('valuemap');
  await cpick(row('religion').locator('select[data-k=vm-src]'), 'agama');
  await row('religion').locator('button[data-k=vm-fetch]').click();
  const vmRows = row('religion').locator('.vm-row');
  await vmRows.first().waitFor();
  // "Nilai kosong → NULL" aktif otomatis (kolom tujuan boleh NULL): '' tidak perlu dipetakan.
  if (!(await row('religion').locator('input[data-k=vm-empty-null]').isChecked())) throw 'opsi kosong → NULL harus aktif otomatis';
  if ((await vmRows.count()) !== 4) throw `daftar nilai asal harus 4 baris (I, K+'k ' digabung, H, 7), ada ${await vmRows.count()}`;
  // Nilai tujuan masih kosong → ditolak di UI sebelum dikirim ke server.
  await page.evaluate(() => document.querySelectorAll('.toast').forEach((t) => t.remove()));
  await page.click('#tr-preview');
  await page.locator('.toast.err').first().waitFor({ timeout: 5000 });
  const enumMap = { I: 'islam', K: 'kristen', H: 'hindu', 7: 'lainnya' };
  for (let i = 0; i < 4; i++) {
    const r = vmRows.nth(i);
    const from = await r.locator('.vm-from').inputValue();
    if (from === '') { await r.locator('input[data-k=vm-null]').check(); continue; }
    if (!(from in enumMap)) throw `nilai asal tak terduga: "${from}"`;
    await r.locator('.vm-to').fill(enumMap[from]);
    await r.locator('.vm-to').press('Tab');
  }
  await page.click('#tr-preview');
  await page.waitForTimeout(500);
  await page.locator('#tr-result .verdict').waitFor({ timeout: 30000 });
  if (await page.locator('#tr-run').isDisabled()) throw 'validasi ganti nilai gagal: ' + (await page.locator('#tr-result').innerText()).slice(0, 800);
  await shot('10d-transfer-ganti-nilai-preflight');
  await page.click('#tr-run');
  await yes();
  await page.locator('#tr-result .stats').waitFor({ timeout: 60000 });
  const vmVerdict = await page.locator('#tr-result .verdict .big').first().innerText();
  console.log('Transfer ganti nilai:', vmVerdict);
  if (!/Terverifikasi/i.test(vmVerdict)) throw 'transfer ganti nilai tidak terverifikasi: ' + vmVerdict;
  await shot('10e-transfer-ganti-nilai');

  // legacy.peg_keluar & app.pegawai_keluar disiapkan integration test (seed_firstfilled).
  step('Transfer kustom: pilih kolom terisi pertama (tgk/tgp/tph → exit_type + exit_date)');
  await pick('tr-src-table', 'peg_keluar');
  await pick('tr-tgt-table', 'pegawai_keluar');
  await row('exit_type').waitFor();
  for (const target of ['exit_type', 'exit_date']) {
    await row(target).locator('select[data-k=mode]').selectOption('firstfilled');
    for (const c of ['tgk', 'tgp', 'tph']) await cpick(row(target).locator('select[data-k=ff-add]'), c);
  }
  await row('exit_type').locator('select[data-k=ff-out]').selectOption('label');
  const labels = ['resigned', 'retired', 'terminated'];
  for (let i = 0; i < 3; i++) {
    await row('exit_type').locator('input[data-k=ff-label]').nth(i).fill(labels[i]);
    await row('exit_type').locator('input[data-k=ff-label]').nth(i).press('Tab');
  }
  await page.click('#tr-preview');
  await page.locator('#tr-result .verdict').waitFor({ timeout: 30000 });
  // Baris dengan resign DAN phk terisi memblokir (default), lengkap dengan contoh.
  if (!(await page.locator('#tr-run').isDisabled())) throw 'baris dengan lebih dari satu kolom terisi harus memblokir';
  if (!(await page.locator('#tr-result').innerText()).includes('lebih dari satu kolom terisi')) throw 'temuan kolom terisi tidak ditampilkan';
  // Panel bentrok: baris 6 (tgk + tph) tampil dengan nama kolom; akui tph (PHK) untuk exit_type & exit_date sekaligus.
  const picks = page.locator('#tr-result select.ff-pick');
  if ((await picks.count()) !== 1) throw `panel bentrok harus 1 kombinasi (tgk + tph), ada ${await picks.count()}`;
  if (!(await page.locator('#tr-result').innerText()).includes('id=6, tgk=2019-01-01, tph=2019-02-02')) throw 'contoh baris bentrok tanpa nama kolom';
  await picks.first().selectOption('tph');
  if ((await row('exit_date').locator('.chip', { hasText: 'tph' }).count()) !== 1) throw 'aturan bentrok tidak ikut ke exit_date';
  await page.click('#tr-preview');
  await page.waitForTimeout(500);
  await page.locator('#tr-result .verdict').waitFor({ timeout: 30000 });
  if (await page.locator('#tr-run').isDisabled()) throw 'validasi kolom terisi gagal: ' + (await page.locator('#tr-result').innerText()).slice(0, 800);
  await shot('10f-transfer-kolom-terisi-preflight');
  await page.click('#tr-run');
  await yes();
  await page.locator('#tr-result .stats').waitFor({ timeout: 60000 });
  const ffVerdict = await page.locator('#tr-result .verdict .big').first().innerText();
  console.log('Transfer kolom terisi:', ffVerdict);
  if (!/Terverifikasi/i.test(ffVerdict)) throw 'transfer kolom terisi tidak terverifikasi: ' + ffVerdict;
  await shot('10g-transfer-kolom-terisi');

  step('Simpan & muat ulang pemetaan kolom');
  await page.click('#tr-save');
  await page.locator('#trs-name').waitFor({ state: 'visible' });
  await page.fill('#trs-name', 'Pemetaan Pegawai Keluar');
  await yes();
  await page.locator('#tr-saved-title', { hasText: 'Pemetaan Pegawai Keluar' }).waitFor({ timeout: 10000 });
  // Kosongkan pemetaan lalu muat kembali dari daftar pemetaan tersimpan
  await page.click('#tr-clear');
  if ((await row('exit_type').locator('select[data-k=mode]').inputValue()) !== '') throw 'pemetaan belum dikosongkan';
  await pick('tr-saved', 'Pemetaan Pegawai Keluar');
  await page.locator('#tr-saved-title', { hasText: 'Pemetaan Pegawai Keluar' }).waitFor({ timeout: 10000 });
  if ((await row('exit_type').locator('select[data-k=mode]').inputValue()) !== 'firstfilled') throw 'mode firstfilled tidak ikut pulih dari pemetaan tersimpan';
  if ((await row('exit_date').locator('.chip', { hasText: 'tph' }).count()) !== 1) throw 'aturan bentrok tidak ikut pulih dari pemetaan tersimpan';

  step('Ekspor & impor pemetaan tersimpan');
  const mapFile = require('path').join(require('os').tmpdir(), 'ads_e2e_pemetaan.json');
  try { require('fs').unlinkSync(mapFile); } catch (_) {}
  await page.click('#tr-saved-export');
  await page.locator('#trx-path').waitFor({ state: 'visible' });
  await page.fill('#trx-path', mapFile);
  await yes();
  await page.locator('.toast.ok', { hasText: 'diekspor' }).waitFor({ timeout: 10000 });
  const exported = JSON.parse(require('fs').readFileSync(mapFile, 'utf8'));
  if (exported.mappings?.[0]?.name !== 'Pemetaan Pegawai Keluar') throw 'file ekspor pemetaan tidak berisi pemetaan yang dipilih';
  await page.click('#tr-saved-import');
  await page.locator('#tri-path').waitFor({ state: 'visible' });
  await page.fill('#tri-path', mapFile);
  await yes();
  await page.locator('.toast', { hasText: 'pemetaan diimpor' }).waitFor({ timeout: 10000 });
  await pick('tr-saved', 'Pemetaan Pegawai Keluar (impor)');
  await page.locator('#tr-saved-title', { hasText: 'Pemetaan Pegawai Keluar (impor)' }).waitFor({ timeout: 10000 });
  if ((await row('exit_type').locator('select[data-k=mode]').inputValue()) !== 'firstfilled') throw 'pemetaan hasil impor tidak memulihkan mode firstfilled';

  step('Halaman Pemetaan Tersimpan: cari, lihat, ganti nama, hapus, buka');
  await page.click('#nav-migrasi .nav-parent');
  await page.locator('#nav-migrasi-menu [data-view=maps]').click();
  const mapItems = page.locator('#maps-list .item');
  await mapItems.first().waitFor();
  if ((await mapItems.count()) !== 2) throw `harus ada 2 pemetaan tersimpan (asli + impor), ada ${await mapItems.count()}`;
  await page.fill('#maps-filter', '(impor)');
  if ((await mapItems.count()) !== 1) throw 'pencarian "(impor)" harus menyisakan 1 pemetaan';
  await page.fill('#maps-filter', 'peg_keluar');
  if ((await mapItems.count()) !== 2) throw 'pencarian menurut nama tabel asal harus menemukan keduanya';
  await page.fill('#maps-filter', 'tidak-ada-yang-cocok');
  if ((await mapItems.count()) !== 0) throw 'pencarian tanpa hasil harus kosong';
  await page.fill('#maps-filter', '');
  const original = page.locator('#maps-list .item', { has: page.locator('.t', { hasText: /^Pemetaan Pegawai Keluar$/ }) });
  await original.click();
  await page.locator('#maps-view h2', { hasText: 'Pemetaan Pegawai Keluar' }).waitFor();
  const detail = await page.locator('#maps-view').innerText();
  for (const t of ['exit_type', 'exit_date', 'Kolom terisi pertama', 'tgk', 'peg_keluar', 'pegawai_keluar']) {
    if (!detail.includes(t)) throw `rincian pemetaan tidak memuat "${t}"`;
  }
  await shot('13-pemetaan-tersimpan');
  // Ganti nama
  await page.click('#maps-view button[data-a=rename]');
  await page.fill('#mpr-name', 'Pemetaan Keluar v2');
  await yes();
  await page.locator('.toast.ok', { hasText: 'Diganti nama' }).waitFor({ timeout: 10000 });
  await page.locator('#maps-view h2', { hasText: 'Pemetaan Keluar v2' }).waitFor();
  if ((await page.locator('#maps-list .t', { hasText: 'Pemetaan Keluar v2' }).count()) !== 1) throw 'nama baru tidak tampil di daftar';
  // Nama yang sudah dipakai pemetaan lain ditolak (toast error ini disengaja)
  await page.click('#maps-view button[data-a=rename]');
  await page.fill('#mpr-name', 'pemetaan pegawai keluar (IMPOR)');
  await yes();
  await page.locator('.toast.err', { hasText: 'Sudah ada pemetaan' }).waitFor({ timeout: 10000 });
  if ((await page.locator('#maps-list .t', { hasText: 'Pemetaan Keluar v2' }).count()) !== 1) throw 'nama berubah padahal ditolak';
  // Hapus yang hasil impor
  await page.locator('#maps-list .item', { has: page.locator('.t', { hasText: '(impor)' }) }).click();
  await page.click('#maps-view button[data-a=delete]');
  await yes();
  await page.locator('.toast', { hasText: 'dihapus' }).first().waitFor({ timeout: 10000 });
  if ((await mapItems.count()) !== 1) throw 'pemetaan hasil impor harus terhapus dari daftar';
  // Buka di Transfer Kustom
  await mapItems.first().click();
  await page.click('#maps-view button[data-a=open]');
  await page.locator('#tr-saved-title', { hasText: 'Pemetaan Keluar v2' }).waitFor({ timeout: 15000 });
  if (!(await page.locator('#view-transfer').evaluate((e) => e.classList.contains('active')))) throw 'Transfer Kustom tidak terbuka';
  if ((await row('exit_type').locator('select[data-k=mode]').inputValue()) !== 'firstfilled') throw 'pemetaan tidak termuat dari halaman Pemetaan Tersimpan';

  step('Pilihan kolom/tabel bisa dicari (editor pemetaan & Lookup)');
  await page.keyboard.press('Meta+7');
  await page.locator('#tr-mapping tr').first().waitFor();
  await pick('tr-src-table', 'pelanggan');
  await pick('tr-tgt-table', 'customer');
  await row('full_name').locator('select[data-k=mode]').selectOption('column');
  const srcSel = row('full_name').locator('select[data-k=src1]');
  const srcInput = srcSel.locator('xpath=..').locator('input.combo-input');
  const srcList = srcSel.locator('xpath=..').locator('.combo-list');
  await srcInput.click();
  await srcInput.fill('nama');
  const names = await srcList.locator('.combo-item').allInnerTexts();
  if (names.length !== 2 || !names.every((t) => t.startsWith('nama_'))) throw `pencarian "nama" harus menyisakan nama_depan & nama_belakang, dapat: ${names}`;
  // Daftar tidak boleh terpotong oleh overflow tabel: titik tengah item pertama harus benar-benar terlihat di layar.
  const hit = await srcList.locator('.combo-item').first().evaluate((el) => {
    const r = el.getBoundingClientRect();
    return el.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
  });
  if (!hit) throw 'daftar pencarian kolom terpotong / tertutup elemen lain';
  await srcInput.fill('zzz-tidak-ada');
  if (!(await srcList.innerText()).includes('Tidak ada yang cocok')) throw 'pesan "Tidak ada yang cocok" tidak tampil';
  await srcInput.fill('tgl');
  await page.keyboard.press('Enter');
  await page.waitForTimeout(150);
  if ((await row('full_name').locator('select[data-k=src1]').inputValue()) !== 'tgl_daftar') throw 'kolom hasil pencarian tidak terpilih';
  // Lookup: tabel & kolom pencocok juga bisa dicari
  await row('full_name').locator('select[data-k=mode]').selectOption('lookup');
  await cpick(row('full_name').locator('select[data-k=lk-table]'), 'cust');
  if ((await row('full_name').locator('select[data-k=lk-table]').inputValue()) !== 'customer') throw 'tabel lookup hasil pencarian tidak terpilih';
  await row('full_name').locator('select[data-k=lk-mcol] option[value=full_name]').waitFor({ state: 'attached' });
  await cpick(row('full_name').locator('select[data-k=lk-mcol]'), 'full');
  if ((await row('full_name').locator('select[data-k=lk-mcol]').inputValue()) !== 'full_name') throw 'kolom pencocok lookup hasil pencarian tidak terpilih';
  await shot('14-pilihan-bisa-dicari');

  step('Transfer kustom: bantuan perbaikan error & lewati baris bermasalah');
  await pick('tr-src-table', 'shift_lama');
  await pick('tr-tgt-table', 'hr_shift');
  await row('employee_id').waitFor();
  await row('tgl').locator('select[data-k=mode]').selectOption('');
  await row('employee_id').locator('select[data-k=mode]').selectOption('lookup');
  await cpick(row('employee_id').locator('select[data-k=add]'), 'nip');
  await row('employee_id').locator('select[data-k=lk-mcol] option[value=nip]').waitFor({ state: 'attached' });
  await cpick(row('employee_id').locator('select[data-k=lk-mcol]'), 'nip');
  await page.click('#tr-preview');
  await page.locator('#tr-result .verdict').waitFor({ timeout: 30000 });
  if (!(await page.locator('#tr-run').isDisabled())) throw 'error lookup & panjang harus memblokir';
  // Buka panel Perbaiki ▾ pada error lookup employee_id lalu pilih Lewati baris yang bermasalah.
  const lkIssue = page.locator('#tr-result .issue-wrap', { hasText: '1445.01.14' });
  await lkIssue.locator('.fix-toggle').click();
  await lkIssue.locator('.fix-panel').waitFor({ state: 'visible' });
  if (!(await lkIssue.locator('.fix-panel').innerText()).includes('Apa artinya:')) throw 'penjelasan bantuan perbaikan tidak tampil';
  await lkIssue.locator('button[data-fix="skip_rows"]').click();
  await yes();
  await page.locator('#tr-result .issue-wrap', { hasText: 'baris dilewati (tidak dimigrasikan)' }).waitFor({ timeout: 30000 });
  if ((await row('employee_id').locator('.chip', { hasText: 'lewati baris bermasalah' }).count()) !== 1) throw 'chip lewati baris bermasalah tidak tampil';
  // Perbaiki ktp: Hapus selain angka, lalu lewati 1 baris yang masih 17 digit.
  const lenIssue = page.locator('#tr-result .issue-wrap', { hasText: 'hr_shift.ktp' }).filter({ hasText: 'Data terpanjang' });
  await lenIssue.locator('.fix-toggle').click();
  await lenIssue.locator('button[data-fix="digits_only"]').click();
  await page.locator('#tr-result .issue-wrap', { hasText: 'Data terpanjang 17 karakter' }).waitFor({ timeout: 30000 });
  const lenIssue2 = page.locator('#tr-result .issue-wrap', { hasText: 'hr_shift.ktp' }).filter({ hasText: 'Data terpanjang' });
  await lenIssue2.locator('.fix-toggle').click();
  await lenIssue2.locator('button[data-fix="skip_rows"]').click();
  await yes();
  await page.locator('#tr-result .verdict .big', { hasText: 'Lolos validasi' }).waitFor({ timeout: 30000 });
  await page.locator('#tr-skip-csv').waitFor({ state: 'visible' });
  if (await page.locator('#tr-run').isDisabled()) throw 'transfer harus siap dijalankan setelah baris bermasalah dilewati: ' + (await page.locator('#tr-result').innerText()).replace(/\s+/g, ' ').slice(0, 1500);
  await shot('14b-bantuan-perbaikan-error');
  // Simpan daftar baris yang dilewati ke CSV
  const skipCsv = require('path').join(require('os').tmpdir(), 'ads_e2e_skipped.csv');
  try { require('fs').unlinkSync(skipCsv); } catch (_) {}
  await page.click('#tr-skip-csv');
  await page.locator('#trk-path').waitFor({ state: 'visible' });
  await page.fill('#trk-path', skipCsv);
  await yes();
  await page.locator('.toast.ok', { hasText: 'baris disimpan ke' }).waitFor({ timeout: 10000 });
  const csvText = require('fs').readFileSync(skipCsv, 'utf8');
  if (!csvText.includes('1445.01.14') || !csvText.includes('32010101010100045')) throw 'isi CSV baris dilewati tidak lengkap: ' + csvText;
  // Jalankan transfer dengan konfirmasi baris yang dilewati
  await page.click('#tr-run');
  await page.locator('#dialog-ack').waitFor({ state: 'visible' });
  await page.check('#dialog-ack');
  await yes();
  await page.locator('#tr-result .stats').waitFor({ timeout: 60000 });
  const skipVerdict = await page.locator('#tr-result .verdict .big').first().innerText();
  if (!/Terverifikasi/i.test(skipVerdict)) throw 'transfer dengan lewati baris tidak terverifikasi: ' + skipVerdict;

  step('Segarkan tabel per koneksi (tabel baru dibuat di luar aplikasi)');
  // DDL lewat API langsung (bukan editor SQL), sehingga cache UI tidak ikut dibuang — seperti migrasi Laravel dari terminal.
  const outside = (connName, db, sql) => page.evaluate(async ([n, d, q]) => {
    const id = conns.find((c) => c.name.startsWith(n)).id;
    const r = await api('query_run', { spec: { session: 'e2e-refresh', conn_id: id, db: d, sql: q, mode: 'auto', max_rows: 10, confirmed: true } });
    await api('query_close', { session: 'e2e-refresh' });
    return r;
  }, [connName, db, sql]);
  // Fungsi selisih nama
  const dn = await page.evaluate(() => [diffNames(['a', 'b'], ['b', 'c']), diffNames(['x'], ['x']), diffNames(['b', 'a'], ['a', 'b'])]);
  if (JSON.stringify(dn) !== JSON.stringify([{ added: ['c'], removed: ['a'] }, { added: [], removed: [] }, { added: [], removed: [] }])) throw 'diffNames salah: ' + JSON.stringify(dn);
  // Explorer: buka app (11.4), buat tabel di luar aplikasi → belum terlihat sampai disegarkan
  await pick('ds-conn', 'Baru 11.4');
  await pickDb('app');
  await page.click('#ds-kind .seg-btn[data-kind="TABLE"]');   // langkah sebelumnya bisa meninggalkan tab Fungsi
  await page.locator('#ds-tables .item').first().waitFor();
  await outside('Baru 11.4', 'app', 'DROP TABLE IF EXISTS refresh_probe');
  await outside('Baru 11.4', 'app', 'CREATE TABLE refresh_probe (id INT PRIMARY KEY)');
  await pickDb('app');
  if ((await page.locator('#ds-tables', { hasText: 'refresh_probe' }).count()) !== 0) throw 'tabel baru sudah tampil tanpa disegarkan (uji tidak membuktikan apa-apa)';
  await page.click('#ds-refresh');
  await page.locator('.toast', { hasText: 'refresh_probe' }).first().waitFor({ timeout: 10000 });
  await page.locator('#ds-tables .item', { hasText: 'refresh_probe' }).waitFor({ timeout: 10000 });
  // Halaman lain ikut segar: pilihan tabel tujuan Transfer (koneksi 11.4 / app) memuat tabel baru
  if ((await page.locator('#tr-tgt-table option[value="refresh_probe"]').count()) !== 1) throw 'pilihan tabel Transfer tidak ikut tersegarkan';
  // Clone: centangan tabel bertahan saat koneksi disegarkan dari halaman Koneksi
  await page.keyboard.press('Meta+6');
  await pick('clone-src', 'Lama 10.1');
  await pick('clone-src-db', 'legacy');
  await page.locator('#clone-tables .cl-item', { hasText: 'kota' }).first().locator('input').check();
  await outside('Lama 10.1', 'legacy', 'DROP TABLE IF EXISTS refresh_probe2');
  await outside('Lama 10.1', 'legacy', 'CREATE TABLE refresh_probe2 (id INT PRIMARY KEY)');
  await page.keyboard.press('Meta+2');
  const lamaRow = page.locator('#conn-list .item', { hasText: 'Lama 10.1' });
  await lamaRow.locator('[data-refresh]').click();
  await page.locator('.toast', { hasText: 'refresh_probe2' }).first().waitFor({ timeout: 10000 });
  await page.keyboard.press('Meta+6');
  await page.locator('#clone-tables .cl-item', { hasText: 'refresh_probe2' }).waitFor({ timeout: 10000 });
  if (!(await page.locator('#clone-tables .cl-item', { hasText: 'kota' }).first().locator('input').isChecked())) throw 'centangan tabel Clone hilang setelah disegarkan';
  await shot('15b-segarkan-tabel');
  // Gagal menyegarkan: cache lama tetap utuh
  const keptCache = await page.evaluate(async () => {
    const before = Object.keys(cache.tables).length;
    let err = '';
    try { await refreshConn('koneksi-tidak-ada'); } catch (e) { err = String(e); }
    return { err, same: Object.keys(cache.tables).length === before };
  });
  if (!keptCache.err || !keptCache.same) throw 'penyegaran yang gagal harus melempar error dan tidak membuang cache: ' + JSON.stringify(keptCache);
  await outside('Baru 11.4', 'app', 'DROP TABLE IF EXISTS refresh_probe');
  await outside('Lama 10.1', 'legacy', 'DROP TABLE IF EXISTS refresh_probe2');

  step('Laporan & panduan');
  await page.keyboard.press('Meta+8');
  await page.locator('#reports-list .item').first().click();
  await page.locator('#report-view .card').first().waitFor();
  await shot('11-laporan');
  await page.keyboard.press('Meta+9');
  await page.fill('#help-search', 'Local Network');
  await page.waitForTimeout(200);
  const visible = await page.locator('#help-body section:not([hidden])').count();
  if (visible < 1) throw 'pencarian panduan kosong';
  await page.fill('#help-search', '');
  await shot('12-panduan');

  const te = await page.evaluate(() => window.__errToasts);
  // Disengaja: koneksi gagal (3399) dan penolakan ganti nilai yang nilai tujuannya belum diisi.
  const expected = [/Connection refused|3399/i, /nilai tujuan untuk ".*" belum diisi/, /Sudah ada pemetaan/];
  const unexpected = te.filter((t) => !expected.some((r) => r.test(t)));
  console.log('\nToast error:', te.length, '· tak terduga:', unexpected.length ? unexpected : 'tidak ada');
  errors.push(...unexpected.map((t) => 'toast: ' + t));
  console.log('JS errors:', errors.length ? errors : 'tidak ada');
  await browser.close();
  process.exit(errors.length ? 1 : 0);
})().catch(async (e) => { console.error('GAGAL:', String(e).split('\n')[0]); try { await PAGE.screenshot({ path: OUT + '/gagal.png' }); console.error('view:', await PAGE.evaluate(() => currentView), '\nq-results:', (await PAGE.locator('#q-results').innerText()).slice(0, 600), '\ntoasts:', await PAGE.locator('.toast').allTextContents()); } catch (_) {} console.error('JS errors:', errors); process.exit(2); });
