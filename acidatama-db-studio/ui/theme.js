// Terapkan tema tersimpan SEBELUM halaman digambar agar tidak ada kedipan warna.
// Nilai: "light" | "dark" | "system" (default). Disimpan di localStorage kunci "ads.theme".
(function () {
  var t = 'system';
  try { t = JSON.parse(localStorage.getItem('ads.theme')) || 'system'; } catch (e) { /* abaikan */ }
  if (t === 'light' || t === 'dark') document.documentElement.setAttribute('data-theme', t);
})();
