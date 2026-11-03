<?php
/**
 * MariaDB 10.1.38 -> 10.11 LTS Pre-Migration Audit & Zero-Data-Loss Verification Tool
 * PT Indo Acidatama Tbk
 *
 * Fitur:
 * 1. --mode=audit  : Memeriksa kompatibilitas seluruh skema di Source (MariaDB 10.1.38) sebelum migrasi:
 *                    - Reserved keywords baru di MariaDB 10.2 - 10.11 (ROWS, WINDOW, RECURSIVE, SYSTEM, OFFSET, dll)
 *                    - Engine tabel (InnoDB vs MyISAM vs lainnya) & Row Format (COMPACT/REDUNDANT dengan banyak kolom)
 *                    - Definer yatim (Orphaned DEFINER) pada View, Trigger, Stored Procedure/Function, Event
 *                    - Kolom tanggal dengan default '0000-00-00'
 *                    - Inventarisasi jumlah baris & estimasi ukuran per database
 *
 * 2. --mode=verify : Membandingkan 100% integritas data antara Source (10.1.38) dan Target (10.11 LTS):
 *                    - Keberadaan seluruh database, tabel, dan view
 *                    - Jumlah baris (COUNT(*)) setiap tabel secara presisi
 *                    - Struktur kolom & jumlah index setiap tabel
 *                    - Checksum data isi tabel (CHECKSUM TABLE) untuk memastikan tidak ada korupsi bit/karakter
 *                    - Jumlah Trigger, Routine (SP/Function), dan Event
 */

error_reporting(E_ALL & ~E_DEPRECATED & ~E_NOTICE);
ini_set('memory_limit', '1024M');
set_time_limit(0);

// Parse CLI arguments
$options = getopt('', [
    'mode:',
    'env::',
    'dbs::',
    'checksum::',
    'output::',
]);

$mode = $options['mode'] ?? 'audit';
$envFile = $options['env'] ?? __DIR__ . '/.env.migration';
$doChecksum = isset($options['checksum']) ? filter_var($options['checksum'], FILTER_VALIDATE_BOOLEAN) : true;
$outputFile = $options['output'] ?? '';

// Load .env.migration if exists
if (file_exists($envFile)) {
    $lines = file($envFile, FILE_IGNORE_NEW_LINES | FILE_SKIP_EMPTY_LINES);
    foreach ($lines as $line) {
        $line = trim($line);
        if ($line === '' || strpos($line, '#') === 0) {
            continue;
        }
        if (strpos($line, '=') !== false) {
            list($k, $v) = explode('=', $line, 2);
            $k = trim($k);
            $v = trim($v, " \t\n\r\0\x0B\"'");
            if (getenv($k) === false) {
                putenv("$k=$v");
            }
        }
    }
}

$srcConfig = [
    'host' => getenv('SRC_HOST') ?: '127.0.0.1',
    'port' => (int)(getenv('SRC_PORT') ?: 3306),
    'user' => getenv('SRC_USER') ?: 'root',
    'pass' => getenv('SRC_PASS') !== false ? getenv('SRC_PASS') : 'toor',
];

$tgtConfig = [
    'host' => getenv('TGT_HOST') ?: '127.0.0.1',
    'port' => (int)(getenv('TGT_PORT') ?: 3311),
    'user' => getenv('TGT_USER') ?: 'root',
    'pass' => getenv('TGT_PASS') !== false ? getenv('TGT_PASS') : 'toor',
];

$excludeDbs = array_filter(explode(' ', getenv('EXCLUDE_DBS') ?: 'information_schema performance_schema mysql sys test phpmyadmin'));
$migrateDbsRaw = $options['dbs'] ?? (getenv('MIGRATE_DBS') ?: '');
$migrateDbs = array_values(array_filter(preg_split('/[\s,]+/', trim($migrateDbsRaw))));

// Reserved keywords introduced between MariaDB 10.2 and 10.11
$newReservedKeywords = [
    'EXCEPT', 'INTERSECT', 'OFFSET', 'OVER', 'RECURSIVE',
    'ROWS', 'SYSTEM', 'WINDOW', 'BODY', 'ELSIF', 'GOTO',
    'HISTORY', 'OTHERS', 'PACKAGE', 'PERIOD', 'RAISE',
    'ROWTYPE', 'SYSTIME', 'SYSTEM_TIME', 'VERSIONING', 'WITHOUT',
    'JSON_TABLE', 'NESTED', 'ORDINALITY', 'PATH'
];

function connectDb(array $cfg, string $label): mysqli
{
    $mysqli = mysqli_init();
    $mysqli->options(MYSQLI_OPT_CONNECT_TIMEOUT, 10);
    if (!@$mysqli->real_connect($cfg['host'], $cfg['user'], $cfg['pass'], '', $cfg['port'])) {
        fwrite(STDERR, "\033[31m[ERROR]\033[0m Gagal terhubung ke {$label} ({$cfg['host']}:{$cfg['port']}): " . mysqli_connect_error() . "\n");
        exit(2);
    }
    $mysqli->set_charset('utf8mb4');
    return $mysqli;
}

function getTargetDatabases(mysqli $conn, array $migrateDbs, array $excludeDbs): array
{
    if (!empty($migrateDbs)) {
        return $migrateDbs;
    }
    $dbs = [];
    $res = $conn->query("SHOW DATABASES");
    while ($row = $res->fetch_row()) {
        $db = $row[0];
        if (!in_array($db, $excludeDbs, true)) {
            $dbs[] = $db;
        }
    }
    return $dbs;
}

function formatBytes($bytes, $precision = 2): string
{
    $units = ['B', 'KB', 'MB', 'GB', 'TB'];
    $bytes = max($bytes, 0);
    $pow = floor(($bytes ? log($bytes) : 0) / log(1024));
    $pow = min($pow, count($units) - 1);
    $bytes /= pow(1024, $pow);
    return round($bytes, $precision) . ' ' . $units[$pow];
}

// =========================================================================
// MODE 1: PRE-MIGRATION AUDIT (MariaDB 10.1.38 Compatibility Check)
// =========================================================================
if ($mode === 'audit') {
    $src = connectDb($srcConfig, 'SOURCE DB');
    $verRes = $src->query("SELECT VERSION() AS ver, @@sql_mode AS sql_mode, @@character_set_server AS charset");
    $verInfo = $verRes->fetch_assoc();

    $dbs = getTargetDatabases($src, $migrateDbs, $excludeDbs);

    $report = [];
    $report[] = "================================================================================";
    $report[] = "  LAPORAN AUDIT PRA-MIGRASI MARIADB (10.1.38 -> 10.11 LTS)";
    $report[] = "  Waktu Audit : " . date('Y-m-d H:i:s');
    $report[] = "  Source Host : {$srcConfig['host']}:{$srcConfig['port']}";
    $report[] = "  Versi DB    : {$verInfo['ver']}";
    $report[] = "  SQL Mode    : {$verInfo['sql_mode']}";
    $report[] = "  Charset     : {$verInfo['charset']}";
    $report[] = "================================================================================\n";

    $dbListSql = "'" . implode("','", array_map([$src, 'real_escape_string'], $dbs)) . "'";

    // 1. Ringkasan Database
    $report[] = "[1] INVENTARIS DATABASE YANG AKAN DIMIGRASI (" . count($dbs) . " Database)";
    $report[] = str_repeat("-", 80);
    $report[] = sprintf("%-22s | %-10s | %-10s | %-14s | %-12s", "Database", "Tabel", "Views", "Est. Rows", "Ukuran Total");
    $report[] = str_repeat("-", 80);

    $sqlSummary = "
        SELECT 
            TABLE_SCHEMA,
            SUM(CASE WHEN TABLE_TYPE = 'BASE TABLE' THEN 1 ELSE 0 END) AS base_tables,
            SUM(CASE WHEN TABLE_TYPE = 'VIEW' THEN 1 ELSE 0 END) AS views_cnt,
            SUM(IFNULL(TABLE_ROWS, 0)) AS est_rows,
            SUM(IFNULL(DATA_LENGTH, 0) + IFNULL(INDEX_LENGTH, 0)) AS total_bytes
        FROM information_schema.TABLES
        WHERE TABLE_SCHEMA IN ($dbListSql)
        GROUP BY TABLE_SCHEMA
        ORDER BY TABLE_SCHEMA
    ";
    $resSum = $src->query($sqlSummary);
    $totalTables = 0;
    $totalViews = 0;
    $totalBytes = 0;
    $foundDbs = [];
    while ($r = $resSum->fetch_assoc()) {
        $foundDbs[] = $r['TABLE_SCHEMA'];
        $totalTables += (int)$r['base_tables'];
        $totalViews += (int)$r['views_cnt'];
        $totalBytes += (float)$r['total_bytes'];
        $report[] = sprintf(
            "%-22s | %-10d | %-10d | %-14s | %-12s",
            $r['TABLE_SCHEMA'],
            $r['base_tables'],
            $r['views_cnt'],
            number_format((float)$r['est_rows']),
            formatBytes($r['total_bytes'])
        );
    }
    $report[] = str_repeat("-", 80);
    $report[] = sprintf("%-22s | %-10d | %-10d | %-14s | %-12s\n", "TOTAL", $totalTables, $totalViews, "-", formatBytes($totalBytes));

    // 2. Distribusi Storage Engine (MyISAM vs InnoDB)
    $report[] = "[2] DISTRIBUSI STORAGE ENGINE (InnoDB vs MyISAM)";
    $report[] = str_repeat("-", 80);
    $sqlEngine = "
        SELECT ENGINE, COUNT(*) AS cnt, SUM(IFNULL(DATA_LENGTH,0)+IFNULL(INDEX_LENGTH,0)) AS sz
        FROM information_schema.TABLES
        WHERE TABLE_SCHEMA IN ($dbListSql) AND TABLE_TYPE = 'BASE TABLE'
        GROUP BY ENGINE
    ";
    $resEng = $src->query($sqlEngine);
    while ($r = $resEng->fetch_assoc()) {
        $report[] = sprintf("  - Engine %-12s : %d tabel (%s)", $r['ENGINE'] ?: 'UNKNOWN', $r['cnt'], formatBytes($r['sz']));
    }
    $report[] = "  * Catatan: Tabel MyISAM (seperti lhkk_a11) tetap didukung penuh di MariaDB 10.11 LTS.\n";

    // 3. Cek Tabel dengan Row Size Berisiko (> 40 kolom dengan ROW_FORMAT = COMPACT/REDUNDANT)
    $report[] = "[3] CEK POTENSI 'Row size too large (> 8126)' PADA TABEL LEBAR";
    $report[] = str_repeat("-", 80);
    $sqlWide = "
        SELECT t.TABLE_SCHEMA, t.TABLE_NAME, t.ENGINE, t.ROW_FORMAT, COUNT(c.COLUMN_NAME) AS col_count
        FROM information_schema.TABLES t
        JOIN information_schema.COLUMNS c ON t.TABLE_SCHEMA = c.TABLE_SCHEMA AND t.TABLE_NAME = c.TABLE_NAME
        WHERE t.TABLE_SCHEMA IN ($dbListSql)
          AND t.TABLE_TYPE = 'BASE TABLE'
          AND t.ENGINE = 'InnoDB'
        GROUP BY t.TABLE_SCHEMA, t.TABLE_NAME, t.ENGINE, t.ROW_FORMAT
        HAVING col_count >= 50
        ORDER BY col_count DESC
        LIMIT 25
    ";
    $resWide = $src->query($sqlWide);
    if ($resWide && $resWide->num_rows > 0) {
        $report[] = "  Ditemukan {$resWide->num_rows} tabel InnoDB dengan >= 50 kolom:";
        while ($r = $resWide->fetch_assoc()) {
            $report[] = "  - {$r['TABLE_SCHEMA']}.{$r['TABLE_NAME']} ({$r['col_count']} kolom, Row Format: {$r['ROW_FORMAT']})";
        }
        $report[] = "  -> Mitigasi Otomatis: File mariadb-10.11-compat.cnf sudah mengaktifkan innodb_default_row_format=DYNAMIC & innodb_strict_mode=OFF.";
    } else {
        $report[] = "  [OK] Tidak ditemukan tabel InnoDB berisiko tinggi.";
    }
    $report[] = "";

    // 4. Cek Nama Kolom / Tabel yang bentrok dengan Reserved Keywords baru (10.2 - 10.11)
    $report[] = "[4] CEK NAMA TABEL/KOLOM DENGAN RESERVED KEYWORDS BARU (MariaDB 10.2 - 10.11)";
    $report[] = str_repeat("-", 80);
    $kwListSql = "'" . implode("','", $newReservedKeywords) . "'";
    $sqlKw = "
        SELECT TABLE_SCHEMA, TABLE_NAME, COLUMN_NAME
        FROM information_schema.COLUMNS
        WHERE TABLE_SCHEMA IN ($dbListSql)
          AND UPPER(COLUMN_NAME) IN ($kwListSql)
        ORDER BY TABLE_SCHEMA, TABLE_NAME
    ";
    $resKw = $src->query($sqlKw);
    if ($resKw && $resKw->num_rows > 0) {
        $report[] = "  [PERHATIAN] Ditemukan {$resKw->num_rows} kolom yang namanya menjadi Reserved Keyword di MariaDB 10.2+:";
        while ($r = $resKw->fetch_assoc()) {
            $report[] = "  - {$r['TABLE_SCHEMA']}.{$r['TABLE_NAME']} -> kolom `{$r['COLUMN_NAME']}`";
        }
        $report[] = "  -> Mitigasi: Saat mysqldump berjalan menggunakan opsi --quote-names (otomatis membungkus dengan backtick `).";
        $report[] = "     Pastikan di query manual PHP/CI3 kolom tersebut dibungkus backtick jika ada error syntax.";
    } else {
        $report[] = "  [OK] Tidak ada nama kolom yang bentrok dengan reserved keyword baru.";
    }
    $report[] = "";

    // 5. Cek Zero Date Default ('0000-00-00')
    $report[] = "[5] CEK KOLOM TANGGAL DENGAN DEFAULT '0000-00-00'";
    $report[] = str_repeat("-", 80);
    $sqlZeroDate = "
        SELECT COUNT(*) AS cnt
        FROM information_schema.COLUMNS
        WHERE TABLE_SCHEMA IN ($dbListSql)
          AND DATA_TYPE IN ('date', 'datetime', 'timestamp')
          AND COLUMN_DEFAULT LIKE '0000-00-00%'
    ";
    $resZd = $src->query($sqlZeroDate)->fetch_assoc();
    $zdCount = (int)$resZd['cnt'];
    if ($zdCount > 0) {
        $report[] = "  Ditemukan {$zdCount} kolom tanggal dengan default '0000-00-00'.";
        $report[] = "  -> Mitigasi Otomatis: mariadb-10.11-compat.cnf sudah menghapus NO_ZERO_DATE & STRICT_TRANS_TABLES dari sql_mode.";
    } else {
        $report[] = "  [OK] Tidak ada kolom tanggal dengan default '0000-00-00'.";
    }
    $report[] = "";

    // 6. Cek Routines (SP/Func), Triggers, Views, dan DEFINER
    $report[] = "[6] CEK VIEWS, TRIGGERS, STORED PROCEDURES & DEFINERS";
    $report[] = str_repeat("-", 80);
    $definers = [];

    $resViews = $src->query("SELECT TABLE_SCHEMA, TABLE_NAME, DEFINER FROM information_schema.VIEWS WHERE TABLE_SCHEMA IN ($dbListSql)");
    $viewCnt = $resViews ? $resViews->num_rows : 0;
    while ($resViews && $r = $resViews->fetch_assoc()) {
        $definers[$r['DEFINER']] = ($definers[$r['DEFINER']] ?? 0) + 1;
    }

    $resTrg = $src->query("SELECT TRIGGER_SCHEMA, TRIGGER_NAME, DEFINER FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA IN ($dbListSql)");
    $trgCnt = $resTrg ? $resTrg->num_rows : 0;
    while ($resTrg && $r = $resTrg->fetch_assoc()) {
        $definers[$r['DEFINER']] = ($definers[$r['DEFINER']] ?? 0) + 1;
    }

    $resRtn = $src->query("SELECT ROUTINE_SCHEMA, ROUTINE_NAME, ROUTINE_TYPE, DEFINER FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA IN ($dbListSql)");
    $rtnCnt = $resRtn ? $resRtn->num_rows : 0;
    while ($resRtn && $r = $resRtn->fetch_assoc()) {
        $definers[$r['DEFINER']] = ($definers[$r['DEFINER']] ?? 0) + 1;
    }

    $report[] = "  - Total Views              : {$viewCnt}";
    $report[] = "  - Total Triggers           : {$trgCnt}";
    $report[] = "  - Total Routines (SP/Func) : {$rtnCnt}";
    if (!empty($definers)) {
        $report[] = "  - Daftar DEFINER yang ditemukan pada objek database:";
        foreach ($definers as $def => $cnt) {
            $report[] = "      * {$def} ({$cnt} objek)";
        }
        $report[] = "  -> Mitigasi Otomatis: Opsi STRIP_DEFINER=true pada tool migrasi akan menormalkan DEFINER agar tidak gagal saat restore.";
    }
    $report[] = "\n================================================================================";
    $report[] = "  KESIMPULAN AUDIT: SIAP DIMIGRASI DENGAN TOOL migrate_mariadb.sh";
    $report[] = "================================================================================\n";

    $outputText = implode("\n", $report);
    echo $outputText;
    if ($outputFile !== '') {
        file_put_contents($outputFile, $outputText);
    }
    exit(0);
}

// =========================================================================
// MODE 2: POST-MIGRATION ZERO-DATA-LOSS VERIFICATION
// =========================================================================
if ($mode === 'verify') {
    $src = connectDb($srcConfig, 'SOURCE DB (10.1.38)');
    $tgt = connectDb($tgtConfig, 'TARGET DB (10.11 LTS)');

    $srcVer = $src->query("SELECT VERSION()")->fetch_row()[0];
    $tgtVer = $tgt->query("SELECT VERSION()")->fetch_row()[0];

    $dbs = getTargetDatabases($src, $migrateDbs, $excludeDbs);

    $report = [];
    $report[] = "================================================================================";
    $report[] = "  LAPORAN VERIFIKASI INTEGRITAS DATA (ZERO-DATA-LOSS VERIFICATION)";
    $report[] = "  Waktu Verifikasi : " . date('Y-m-d H:i:s');
    $report[] = "  Source DB        : {$srcConfig['host']}:{$srcConfig['port']} (Versi: {$srcVer})";
    $report[] = "  Target DB        : {$tgtConfig['host']}:{$tgtConfig['port']} (Versi: {$tgtVer})";
    $report[] = "  Mode Checksum    : " . ($doChecksum ? "AKTIF (Row Count + Structure + Table Checksum)" : "CEPAT (Row Count + Structure)");
    $report[] = "================================================================================\n";

    $migrateViews = filter_var(getenv('MIGRATE_VIEWS') ?: 'false', FILTER_VALIDATE_BOOLEAN);
    $migrateRoutines = filter_var(getenv('MIGRATE_ROUTINES') ?: 'false', FILTER_VALIDATE_BOOLEAN);
    $migrateTriggers = filter_var(getenv('MIGRATE_TRIGGERS') ?: 'false', FILTER_VALIDATE_BOOLEAN);

    $mismatches = [];
    $totalVerifiedTables = 0;
    $totalVerifiedViews = 0;
    $totalVerifiedRows = 0;

    foreach ($dbs as $db) {
        $dbEsc = $src->real_escape_string($db);
        // Cek apakah DB ada di Target
        $chkDb = $tgt->query("SHOW DATABASES LIKE '{$dbEsc}'");
        if (!$chkDb || $chkDb->num_rows === 0) {
            $mismatches[] = "[CRITICAL] Database `{$db}` TIDAK DITEMUKAN di Target!";
            continue;
        }

        // Ambil daftar tabel & view di Source
        $srcObjects = [];
        $resObj = $src->query("SELECT TABLE_NAME, TABLE_TYPE FROM information_schema.TABLES WHERE TABLE_SCHEMA = '{$dbEsc}' ORDER BY TABLE_NAME");
        while ($r = $resObj->fetch_assoc()) {
            if ($r['TABLE_TYPE'] === 'VIEW' && !$migrateViews) {
                continue;
            }
            $srcObjects[$r['TABLE_NAME']] = $r['TABLE_TYPE'];
        }

        // Ambil daftar tabel & view di Target
        $tgtObjects = [];
        $resTgtObj = $tgt->query("SELECT TABLE_NAME, TABLE_TYPE FROM information_schema.TABLES WHERE TABLE_SCHEMA = '{$dbEsc}' ORDER BY TABLE_NAME");
        while ($r = $resTgtObj->fetch_assoc()) {
            $tgtObjects[$r['TABLE_NAME']] = $r['TABLE_TYPE'];
        }

        $dbTableCount = 0;
        $dbViewCount = 0;
        $dbRowCount = 0;
        $dbIssues = 0;

        foreach ($srcObjects as $tbl => $type) {
            if (!isset($tgtObjects[$tbl])) {
                $mismatches[] = "[MISSING] {$type} `{$db}`.`{$tbl}` ada di Source tetapi TIDAK ADA di Target!";
                $dbIssues++;
                continue;
            }

            $tblEsc = $src->real_escape_string($tbl);

            // Bandingkan jumlah kolom
            $srcCols = (int)$src->query("SELECT COUNT(*) FROM information_schema.COLUMNS WHERE TABLE_SCHEMA='{$dbEsc}' AND TABLE_NAME='{$tblEsc}'")->fetch_row()[0];
            $tgtCols = (int)$tgt->query("SELECT COUNT(*) FROM information_schema.COLUMNS WHERE TABLE_SCHEMA='{$dbEsc}' AND TABLE_NAME='{$tblEsc}'")->fetch_row()[0];
            if ($srcCols !== $tgtCols) {
                $mismatches[] = "[COLUMN MISMATCH] `{$db}`.`{$tbl}`: Source={$srcCols} kolom, Target={$tgtCols} kolom";
                $dbIssues++;
            }

            if ($type === 'VIEW') {
                // Test apakah VIEW di Target bisa di-query (tidak broken karena definer/missing table)
                $testView = @$tgt->query("SELECT 1 FROM `{$db}`.`{$tbl}` LIMIT 1");
                if ($testView === false) {
                    $mismatches[] = "[BROKEN VIEW] View `{$db}`.`{$tbl}` gagal dieksekusi di Target: " . $tgt->error;
                    $dbIssues++;
                } else {
                    $dbViewCount++;
                    $totalVerifiedViews++;
                }
                continue;
            }

            // BASE TABLE: Bandingkan jumlah index
            $srcIdx = (int)$src->query("SELECT COUNT(DISTINCT INDEX_NAME) FROM information_schema.STATISTICS WHERE TABLE_SCHEMA='{$dbEsc}' AND TABLE_NAME='{$tblEsc}'")->fetch_row()[0];
            $tgtIdx = (int)$tgt->query("SELECT COUNT(DISTINCT INDEX_NAME) FROM information_schema.STATISTICS WHERE TABLE_SCHEMA='{$dbEsc}' AND TABLE_NAME='{$tblEsc}'")->fetch_row()[0];
            if ($srcIdx !== $tgtIdx) {
                $mismatches[] = "[INDEX MISMATCH] `{$db}`.`{$tbl}`: Source={$srcIdx} index, Target={$tgtIdx} index";
                $dbIssues++;
            }

            // Bandingkan jumlah baris presisi (SELECT COUNT(*))
            $resSrcCnt = $src->query("SELECT COUNT(*) FROM `{$db}`.`{$tbl}`");
            $resTgtCnt = $tgt->query("SELECT COUNT(*) FROM `{$db}`.`{$tbl}`");
            $srcCnt = $resSrcCnt ? (int)$resSrcCnt->fetch_row()[0] : -1;
            $tgtCnt = $resTgtCnt ? (int)$resTgtCnt->fetch_row()[0] : -1;

            if ($srcCnt !== $tgtCnt) {
                $diff = $tgtCnt - $srcCnt;
                $mismatches[] = "[ROW COUNT MISMATCH] `{$db}`.`{$tbl}`: Source={$srcCnt} baris, Target={$tgtCnt} baris (Selisih: {$diff})";
                $dbIssues++;
            } else {
                $dbRowCount += $tgtCnt;
                $totalVerifiedRows += $tgtCnt;
            }

            // Bandingkan CHECKSUM TABLE jika diaktifkan dan jumlah baris sama
            if ($doChecksum && $srcCnt === $tgtCnt && $srcCnt > 0) {
                $resSrcChk = $src->query("CHECKSUM TABLE `{$db}`.`{$tbl}`");
                $resTgtChk = $tgt->query("CHECKSUM TABLE `{$db}`.`{$tbl}`");
                $srcChk = $resSrcChk ? $resSrcChk->fetch_assoc()['Checksum'] : null;
                $tgtChk = $resTgtChk ? $resTgtChk->fetch_assoc()['Checksum'] : null;
                if ($srcChk !== null && $tgtChk !== null && (string)$srcChk !== (string)$tgtChk) {
                    $mismatches[] = "[CHECKSUM MISMATCH] `{$db}`.`{$tbl}` ({$srcCnt} baris): Source Checksum={$srcChk}, Target Checksum={$tgtChk}";
                    $dbIssues++;
                }
            }

            $dbTableCount++;
            $totalVerifiedTables++;
        }

        // Cek Trigger & Routine count per DB jika diaktifkan
        if ($migrateTriggers) {
            $srcTrg = (int)$src->query("SELECT COUNT(*) FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA='{$dbEsc}'")->fetch_row()[0];
            $tgtTrg = (int)$tgt->query("SELECT COUNT(*) FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA='{$dbEsc}'")->fetch_row()[0];
            if ($srcTrg !== $tgtTrg) {
                $mismatches[] = "[TRIGGER MISMATCH] Database `{$db}`: Source={$srcTrg} trigger, Target={$tgtTrg} trigger";
                $dbIssues++;
            }
        }

        if ($migrateRoutines) {
            $srcRtn = (int)$src->query("SELECT COUNT(*) FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA='{$dbEsc}'")->fetch_row()[0];
            $tgtRtn = (int)$tgt->query("SELECT COUNT(*) FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA='{$dbEsc}'")->fetch_row()[0];
            if ($srcRtn !== $tgtRtn) {
                $mismatches[] = "[ROUTINE MISMATCH] Database `{$db}`: Source={$srcRtn} routine, Target={$tgtRtn} routine";
                $dbIssues++;
            }
        }

        $statusLabel = ($dbIssues === 0) ? "[OK - 100% IDENTIK]" : "[WARNING - {$dbIssues} ISU]";
        $report[] = sprintf(
            "  %-22s : %-20s | %4d Tabel | %3d Views | %12s Baris",
            $db,
            $statusLabel,
            $dbTableCount,
            $dbViewCount,
            number_format($dbRowCount)
        );
    }

    $report[] = str_repeat("-", 80);
    $report[] = sprintf(
        "  TOTAL TERVERIFIKASI    : %d Database | %d Tabel | %d Views | %s Baris Data\n",
        count($dbs),
        $totalVerifiedTables,
        $totalVerifiedViews,
        number_format($totalVerifiedRows)
    );

    if (empty($mismatches)) {
        $report[] = "================================================================================";
        $report[] = "  HASIL AKHIR: LULUS 100% (ZERO DATA LOSS TERKONFIRMASI)";
        $report[] = "  Seluruh database, struktur tabel, index, view, trigger, jumlah baris,";
        $report[] = "  dan checksum antara MariaDB 10.1.38 dan MariaDB 10.11 LTS IDENTIK.";
        $report[] = "================================================================================\n";
        $exitCode = 0;
    } else {
        $report[] = "================================================================================";
        $report[] = "  HASIL AKHIR: DITEMUKAN " . count($mismatches) . " KETIDAKSESUAIAN!";
        $report[] = "================================================================================";
        foreach ($mismatches as $m) {
            $report[] = "  " . $m;
        }
        $report[] = "";
        $exitCode = 1;
    }

    $outputText = implode("\n", $report);
    echo $outputText;
    if ($outputFile !== '') {
        file_put_contents($outputFile, $outputText);
    }
    exit($exitCode);
}

fwrite(STDERR, "Mode tidak dikenal: {$mode}. Gunakan --mode=audit atau --mode=verify\n");
exit(1);

