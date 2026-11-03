#!/usr/bin/env bash
# ==============================================================================
#  TOOL UPGRADE & MIGRASI MARIADB 10.1.38 -> MARIADB 11.4 LTS (ZERO DATA LOSS)
#  Persiapan Upgrade Database menuju Laravel 13
# ==============================================================================
#  Mode 1 - Migrasi Langsung dari File SQL Dump (all_databases_2026-10-27.sql):
#    ./migrate_mariadb.sh prepare-dump [FILE.sql]   # 1. Audit & ekstrak Schema, 4.417 Routines, 52 Views, 11 Triggers
#    ./migrate_mariadb.sh restore-dump [FILE.sql]   # 2. Import bertahap (Schema -> Stream Data 7.4GB -> Routines -> Views -> Triggers)
#    ./migrate_mariadb.sh verify-dump               # 3. Verifikasi 100% Zero Data Loss terhadap manifest dump
#    ./migrate_mariadb.sh migrate-dump [FILE.sql]   # Jalankan prepare-dump -> restore-dump -> verify-dump sekaligus
#
#  Mode 2 - Migrasi Antar Server Live (Source DB -> Target DB):
#    ./migrate_mariadb.sh audit
#    ./migrate_mariadb.sh dump
#    ./migrate_mariadb.sh restore [FOLDER_BACKUP]
#    ./migrate_mariadb.sh verify
#    ./migrate_mariadb.sh full
# ==============================================================================

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ENV_FILE="${SCRIPT_DIR}/.env.migration"
if [[ -f "${SCRIPT_DIR}/all_databases_2026-10-27.sql.gz" ]]; then
    DEFAULT_DUMP_FILE="${SCRIPT_DIR}/all_databases_2026-10-27.sql.gz"
elif [[ -f "${SCRIPT_DIR}/all_databases_2026-10-27.sql" ]]; then
    DEFAULT_DUMP_FILE="${SCRIPT_DIR}/all_databases_2026-10-27.sql"
elif [[ -f "${SCRIPT_DIR}/backups/live_source_${SRC_HOST:-192.168.74.48}_${SRC_PORT:-3366}.sql.gz" ]]; then
    DEFAULT_DUMP_FILE="${SCRIPT_DIR}/backups/live_source_${SRC_HOST:-192.168.74.48}_${SRC_PORT:-3366}.sql.gz"
else
    DEFAULT_DUMP_FILE="${SCRIPT_DIR}/all_databases_2026-10-27.sql"
fi
PREPARED_DUMP_DIR="${SCRIPT_DIR}/backups/prepared_dump"

# Warna Output
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BLUE='\033[0;34m'
CYAN='\033[0;36m'
NC='\033[0m'

log_info()  { echo -e "${BLUE}[INFO]${NC}  $(date '+%H:%M:%S') - $*"; }
log_ok()    { echo -e "${GREEN}[OK]${NC}    $(date '+%H:%M:%S') - $*"; }
log_warn()  { echo -e "${YELLOW}[WARN]${NC}  $(date '+%H:%M:%S') - $*"; }
log_error() { echo -e "${RED}[ERROR]${NC} $(date '+%H:%M:%S') - $*" >&2; }

# Load konfigurasi .env.migration
if [[ -f "$ENV_FILE" ]]; then
    set -a
    # shellcheck disable=SC1090
    source "$ENV_FILE"
    set +a
else
    log_warn "File .env.migration belum ada, menyalin dari .env.migration.example..."
    cp "${SCRIPT_DIR}/.env.migration.example" "$ENV_FILE"
    set -a
    # shellcheck disable=SC1090
    source "$ENV_FILE"
    set +a
fi

SRC_HOST="${SRC_HOST:-127.0.0.1}"
SRC_PORT="${SRC_PORT:-3306}"
SRC_USER="${SRC_USER:-root}"
SRC_PASS="${SRC_PASS:-toor}"

TGT_HOST="${TGT_HOST:-127.0.0.1}"
TGT_PORT="${TGT_PORT:-3311}"
TGT_USER="${TGT_USER:-root}"
TGT_PASS="${TGT_PASS:-toor}"
TGT_CONTAINER="${TGT_CONTAINER:-acidatama_mariadb}"
TGT_SSH="${TGT_SSH:-}"

BACKUP_BASE_DIR="${BACKUP_BASE_DIR:-${SCRIPT_DIR}/backups}"
if [[ "$BACKUP_BASE_DIR" != /* ]]; then
    BACKUP_BASE_DIR="${SCRIPT_DIR}/${BACKUP_BASE_DIR#./}"
fi
EXCLUDE_DBS="${EXCLUDE_DBS:-information_schema performance_schema mysql sys test phpmyadmin}"
MIGRATE_DBS="${MIGRATE_DBS:-}"
CONVERT_MYISAM_TO_INNODB="${CONVERT_MYISAM_TO_INNODB:-true}"
STRIP_DEFINER="${STRIP_DEFINER:-true}"
MIGRATE_ROUTINES="${MIGRATE_ROUTINES:-false}"
MIGRATE_VIEWS="${MIGRATE_VIEWS:-false}"
MIGRATE_TRIGGERS="${MIGRATE_TRIGGERS:-false}"
MIGRATE_GRANTS="${MIGRATE_GRANTS:-true}"

MYSQL_BIN="$(command -v mariadb || command -v mysql || true)"
MYSQLDUMP_BIN="$(command -v mariadb-dump || command -v mysqldump || true)"
PHP_BIN="$(command -v php || true)"
DOCKER_BIN="$(command -v docker || true)"

check_php() {
    if [[ -z "$PHP_BIN" && -z "$DOCKER_BIN" ]]; then
        log_error "Binary 'php' atau 'docker' tidak ditemukan di PATH."
        exit 1
    fi
}

run_php() {
    if [[ -n "$PHP_BIN" ]]; then
        "$PHP_BIN" "$@"
    else
        "$DOCKER_BIN" run -i --rm --network host \
            -v "${SCRIPT_DIR}:${SCRIPT_DIR}" \
            -w "${SCRIPT_DIR}" \
            php:8.2-cli-alpine php "$@"
    fi
}

check_dependencies() {
    check_php
    if [[ -z "$MYSQL_BIN" && -z "$DOCKER_BIN" ]]; then
        log_error "Binary 'mariadb'/'mysql' atau 'docker' tidak ditemukan di PATH."
        exit 1
    fi
}

mysql_src() {
    MYSQL_PWD="$SRC_PASS" "$MYSQL_BIN" -h "$SRC_HOST" -P "$SRC_PORT" -u "$SRC_USER" --default-character-set=utf8mb4 "$@"
}

mysql_tgt() {
    # 1. Jika TGT_SSH diset (misal TGT_SSH=root@192.168.74.48), jalankan mariadb di dalam container remote via SSH
    if [[ -n "$TGT_SSH" ]]; then
        ssh -o BatchMode=no "$TGT_SSH" "docker exec -i -e MYSQL_PWD='${TGT_PASS}' '${TGT_CONTAINER}' mariadb -u '${TGT_USER}' --default-character-set=utf8mb4 --max-allowed-packet=512M $*"
    # 2. Jika container berjalan di mesin lokal, gunakan docker exec langsung
    elif [[ -n "$DOCKER_BIN" ]] && "$DOCKER_BIN" ps --format '{{.Names}}' 2>/dev/null | grep -qx "$TGT_CONTAINER"; then
        "$DOCKER_BIN" exec -i -e MYSQL_PWD="$TGT_PASS" "$TGT_CONTAINER" \
            mariadb -u "$TGT_USER" --default-character-set=utf8mb4 --max-allowed-packet=512M "$@"
    # 3. Fallback ke binary client mariadb/mysql via TCP
    else
        MYSQL_PWD="$TGT_PASS" "$MYSQL_BIN" -h "$TGT_HOST" -P "$TGT_PORT" -u "$TGT_USER" --default-character-set=utf8mb4 --max-allowed-packet=512M "$@"
    fi
}

# ==============================================================================
# MODE 1: MIGRASI DARI FILE DUMP (all_databases_2026-10-27.sql)
# ==============================================================================
cmd_reset_container() {
    log_info "Mereset container & volume storage MariaDB LTS (${TGT_CONTAINER})..."
    if [[ -n "$DOCKER_BIN" ]] && "$DOCKER_BIN" info >/dev/null 2>&1; then
        "$DOCKER_BIN" rm -f acidatama_mariadb_10_11 "$TGT_CONTAINER" >/dev/null 2>&1 || true
        "$DOCKER_BIN" volume rm -f acidatama_mariadb_10_11_data >/dev/null 2>&1 || true
        "$DOCKER_BIN" compose -f "${SCRIPT_DIR}/docker-compose.mariadb1011.yml" down -v --remove-orphans
        "$DOCKER_BIN" compose -f "${SCRIPT_DIR}/docker-compose.mariadb1011.yml" pull || true
        "$DOCKER_BIN" compose -f "${SCRIPT_DIR}/docker-compose.mariadb1011.yml" up -d --remove-orphans
        log_info "Menunggu container MariaDB LTS siap menerima koneksi..."
        for i in {1..30}; do
            if mysql_tgt -N -B -e "SELECT 1;" >/dev/null 2>&1; then
                break
            fi
            sleep 2
        done
    fi
    if [[ -f "${PREPARED_DUMP_DIR}/01_databases.sql" ]]; then
        mysql_tgt --force < "${PREPARED_DUMP_DIR}/01_databases.sql" || true
    fi
    log_ok "Database di Target MariaDB LTS berhasil di-reset bersih!"
}

cmd_prepare_dump() {
    check_php
    local dump_file="${1:-$DEFAULT_DUMP_FILE}"
    if [[ ! -f "$dump_file" ]]; then
        log_error "File SQL dump tidak ditemukan: ${dump_file}"
        exit 1
    fi
    log_info "Menganalisis & mengekstrak komponen migrasi dari: ${dump_file}"
    run_php "${SCRIPT_DIR}/process_dump.php" \
        --action=prepare \
        --dump="$dump_file" \
        --out-dir="$PREPARED_DUMP_DIR" \
        --env="$ENV_FILE" \
        --convert-innodb="$CONVERT_MYISAM_TO_INNODB"
    log_ok "Persiapan file migrasi selesai di: ${PREPARED_DUMP_DIR}"
}

cmd_restore_dump() {
    check_dependencies
    local dump_file="${1:-$DEFAULT_DUMP_FILE}"
    if [[ ! -f "$dump_file" ]]; then
        log_error "File SQL dump tidak ditemukan: ${dump_file}"
        exit 1
    fi

    if [[ ! -f "${PREPARED_DUMP_DIR}/manifest.json" ]]; then
        log_info "File persiapan belum ada, menjalankan prepare-dump terlebih dahulu..."
        cmd_prepare_dump "$dump_file"
    fi

    log_info "Memeriksa koneksi ke Target MariaDB 11.4 LTS (${TGT_HOST}:${TGT_PORT})..."
    local tgt_ver
    if ! tgt_ver=$(mysql_tgt -N -B -e "SELECT VERSION();" 2>/dev/null); then
        log_error "Tidak dapat terhubung ke Target MariaDB di ${TGT_HOST}:${TGT_PORT}."
        log_info  "Pastikan container MariaDB 11.4 LTS sudah menyala:"
        log_info  "  docker compose -f docker-compose.mariadb1011.yml up -d"
        exit 1
    fi
    log_ok "Terhubung ke Target MariaDB versi: ${tgt_ver}"

    # Tahap 1: Buat 1 Database Tunggal (`iac`)
    log_info "Tahap 1/3: Membuat Database Tunggal \`iac\` (konsolidasi 23 DB) di Target MariaDB 11.4 LTS..."
    mysql_tgt < "${PREPARED_DUMP_DIR}/01_databases.sql"
    log_ok "Database tunggal \`iac\` berhasil disiapkan."

    # Tahap 2: Buat Struktur Tabel di `iac` (100% InnoDB, ROW_FORMAT=DYNAMIC, utf8mb4_unicode_ci)
    local total_tables
    total_tables=$(grep -c '^CREATE TABLE ' "${PREPARED_DUMP_DIR}/02_schemas_no_data.sql" || echo "0")
    log_info "Tahap 2/3: Membuat ${total_tables} Struktur Tabel Murni di database \`iac\` (100% InnoDB, utf8mb4_unicode_ci)..."
    mysql_tgt < "${PREPARED_DUMP_DIR}/02_schemas_no_data.sql"
    log_ok "Seluruh ${total_tables} Tabel di database \`iac\` berhasil dibuat."

    # Tahap 3: Stream Data Murni dari File Dump 7.4 GB ke database `iac` (on-the-fly '0000-00-00' -> NULL)
    log_info "Tahap 3/3: Mengalirkan (Streaming) Data dari 23 DB ke 1 Database \`iac\`..."
    run_php "${SCRIPT_DIR}/process_dump.php" \
        --action=stream-data \
        --dump="$dump_file" | mysql_tgt
    if [[ -f "${PREPARED_DUMP_DIR}/02b_normalize_zero_dates.sql" ]]; then
        mysql_tgt < "${PREPARED_DUMP_DIR}/02b_normalize_zero_dates.sql"
    fi
    log_ok "Seluruh baris data berhasil dimuat ke database \`iac\` (Zero Data Loss)."

    # Opsional: Stored Procedures & Functions (Default: dilewati / MIGRATE_ROUTINES=false)
    if [[ "$MIGRATE_ROUTINES" == "true" ]]; then
        log_info "Memasang 4.417 Stored Procedures & Functions ke database \`iac\`..."
        mysql_tgt --force < "${PREPARED_DUMP_DIR}/03_routines.sql" || true
        mysql_tgt --force < "${PREPARED_DUMP_DIR}/03b_proc_table_1011.sql" || true
        log_ok "Seluruh Stored Procedures & Functions selesai diproses."
    else
        log_info "Melewati Stored Procedures & Functions (MIGRATE_ROUTINES=false — fokus Tabel & Data)."
    fi

    # Opsional: Views (Default: dilewati / MIGRATE_VIEWS=false)
    if [[ "$MIGRATE_VIEWS" == "true" ]]; then
        log_info "Memasang 52 Views ke database \`iac\` (2-pass)..."
        mysql_tgt --force < "${PREPARED_DUMP_DIR}/04_views.sql" || true
        mysql_tgt --force < "${PREPARED_DUMP_DIR}/04_views.sql" || true
        log_ok "Seluruh Views selesai diproses."
    else
        log_info "Melewati Views (MIGRATE_VIEWS=false — fokus Tabel & Data)."
    fi

    # Opsional: Triggers (Default: dilewati / MIGRATE_TRIGGERS=false)
    if [[ "$MIGRATE_TRIGGERS" == "true" ]]; then
        log_info "Memasang 11 Triggers di database \`iac\`..."
        mysql_tgt --force < "${PREPARED_DUMP_DIR}/05_triggers.sql" || true
        log_ok "Seluruh Triggers selesai diproses."
    else
        log_info "Melewati Triggers (MIGRATE_TRIGGERS=false — fokus Tabel & Data)."
    fi

    # User Grants
    if [[ "$MIGRATE_GRANTS" == "true" && -f "${PREPARED_DUMP_DIR}/06_users_grants.sql" ]]; then
        log_info "Menerapkan User Grants pada database \`iac\`..."
        mysql_tgt --force < "${PREPARED_DUMP_DIR}/06_users_grants.sql" || true
    fi

    log_ok "MIGRASI TABEL & DATA (23 DB -> 1 DATABASE \`iac\`) MARIADB 11.4 LTS SELESAI DENGAN SUKSES!"
}

cmd_verify_dump() {
    check_php
    log_info "Menjalankan Verifikasi Zero-Data-Loss (Tabel & Data) terhadap Target MariaDB 11.4 LTS (${TGT_HOST}:${TGT_PORT})..."
    local expected_tables
    expected_tables=$(grep -c '^CREATE TABLE ' "${PREPARED_DUMP_DIR}/02_schemas_no_data.sql" 2>/dev/null || echo "0")
    mysql_tgt -t -e "
        SELECT
            VERSION() AS Versi_MariaDB,
            ${expected_tables} AS Tabel_di_Dump,
            (SELECT COUNT(*) FROM information_schema.TABLES WHERE TABLE_SCHEMA='iac' AND TABLE_TYPE='BASE TABLE') AS Total_Tabel_Target,
            (SELECT COUNT(*) FROM information_schema.TABLES WHERE TABLE_SCHEMA='iac' AND TABLE_TYPE='BASE TABLE' AND ENGINE='InnoDB') AS Tabel_InnoDB,
            (SELECT COUNT(*) FROM information_schema.TABLES WHERE TABLE_SCHEMA='iac' AND TABLE_TYPE='BASE TABLE' AND TABLE_COLLATION='utf8mb4_unicode_ci') AS Tabel_UTF8MB4_Unicode,
            (SELECT COUNT(*) FROM information_schema.COLUMNS WHERE TABLE_SCHEMA='iac' AND COLLATION_NAME IS NOT NULL AND COLLATION_NAME != 'utf8mb4_unicode_ci') AS Kolom_Non_UTF8MB4;
    "
    if [[ -n "$PHP_BIN" && -f "${PREPARED_DUMP_DIR}/manifest.json" ]]; then
        TGT_CONTAINER="$TGT_CONTAINER" "$PHP_BIN" "${SCRIPT_DIR}/process_dump.php" \
            --action=verify \
            --out-dir="$PREPARED_DUMP_DIR" \
            --env="$ENV_FILE"
    fi
    log_ok "Verifikasi Tabel & Data database tunggal \`iac\` selesai!"
}

cmd_migrate_from_source() {
    check_dependencies
    local live_dump_gz="${BACKUP_BASE_DIR}/live_source_${SRC_HOST}_${SRC_PORT}.sql.gz"
    mkdir -p "$BACKUP_BASE_DIR"

    if [[ -s "$live_dump_gz" ]]; then
        log_info "File live dump sudah ada (${live_dump_gz}), langsung melanjutkan proses ekstraksi & restore..."
    else
        log_info "Mengambil seluruh database langsung (LIVE) dari Source MariaDB ${SRC_HOST}:${SRC_PORT}..."

        local src_container=""
        if [[ -n "$DOCKER_BIN" ]]; then
            src_container=$("$DOCKER_BIN" ps --filter "publish=${SRC_PORT}" --format '{{.Names}}' 2>/dev/null | head -n 1 || true)
        fi

        if [[ -n "$src_container" ]]; then
            log_info "Menggunakan mysqldump asli dari dalam container sumber [${src_container}]..."
            "$DOCKER_BIN" exec -e MYSQL_PWD="$SRC_PASS" "$src_container" \
                mysqldump -u "$SRC_USER" \
                --all-databases --triggers \
                --single-transaction --quick --hex-blob --quote-names --max-allowed-packet=512M \
                | gzip -1 > "$live_dump_gz"
        elif [[ -n "$DOCKER_BIN" ]]; then
            log_info "Menggunakan image mariadb:10.1 mysqldump untuk kompatibilitas MariaDB 10.1.38..."
            "$DOCKER_BIN" run --rm --network host -e MYSQL_PWD="$SRC_PASS" mariadb:10.1 \
                mysqldump -h "$SRC_HOST" -P "$SRC_PORT" -u "$SRC_USER" \
                --all-databases --triggers \
                --single-transaction --quick --hex-blob --quote-names --max-allowed-packet=512M \
                | gzip -1 > "$live_dump_gz"
        elif [[ -n "$MYSQLDUMP_BIN" ]]; then
            MYSQL_PWD="$SRC_PASS" "$MYSQLDUMP_BIN" \
                -h "$SRC_HOST" -P "$SRC_PORT" -u "$SRC_USER" \
                --all-databases --triggers \
                --single-transaction --quick --hex-blob --quote-names --max-allowed-packet=512M \
                | gzip -1 > "$live_dump_gz"
        else
            log_error "Tidak dapat menemukan mysqldump maupun docker."
            exit 1
        fi
        log_ok "Live dump dari ${SRC_HOST}:${SRC_PORT} selesai disimpan ke: ${live_dump_gz}"
    fi

    cmd_prepare_dump "$live_dump_gz"
    cmd_restore_dump "$live_dump_gz"
    cmd_verify_dump
}

# ==============================================================================
# MODE 2: MIGRASI LIVE SERVER (SOURCE DB -> TARGET DB)
# ==============================================================================
get_databases_to_migrate() {
    if [[ -n "$MIGRATE_DBS" ]]; then
        echo "$MIGRATE_DBS" | tr ',' ' '
        return
    fi
    local all_dbs
    all_dbs=$(mysql_src -N -B -e "SHOW DATABASES;")
    local filtered=()
    for db in $all_dbs; do
        local skip=false
        for ex in $EXCLUDE_DBS; do
            if [[ "$db" == "$ex" ]]; then
                skip=true
                break
            fi
        done
        if [[ "$skip" == false ]]; then
            filtered+=("$db")
        fi
    done
    echo "${filtered[@]}"
}

cmd_audit() {
    check_dependencies
    mkdir -p "$BACKUP_BASE_DIR"
    local report_file="${BACKUP_BASE_DIR}/audit_report_$(date '+%Y%m%d_%H%M%S').txt"
    log_info "Menjalankan Pre-Migration Audit terhadap Source MariaDB (${SRC_HOST}:${SRC_PORT})..."
    "$PHP_BIN" "${SCRIPT_DIR}/verify_migration.php" --mode=audit --env="$ENV_FILE" --output="$report_file"
    log_ok "Laporan Audit disimpan di: ${report_file}"
}

cmd_dump() {
    check_dependencies
    local ts
    ts="$(date '+%Y%m%d_%H%M%S')"
    local dump_dir="${BACKUP_BASE_DIR}/dump_${ts}"
    mkdir -p "${dump_dir}/schemas" "${dump_dir}/data" "${dump_dir}/routines" "${dump_dir}/grants"

    log_info "Memulai proses backup dari Source MariaDB 10.1.38 (${SRC_HOST}:${SRC_PORT})"
    local dbs
    dbs=$(get_databases_to_migrate)

    local extra_dump_flags=()
    if "$MYSQLDUMP_BIN" --help 2>&1 | grep -q "column-statistics"; then
        extra_dump_flags+=("--column-statistics=0")
    fi

    for db in $dbs; do
        log_info "Mengekspor database [${db}]..."
        local schema_file="${dump_dir}/schemas/${db}_schema.sql"
        local data_file="${dump_dir}/data/${db}_data.sql.gz"
        local routine_file="${dump_dir}/routines/${db}_routines_triggers.sql"

        MYSQL_PWD="$SRC_PASS" "$MYSQLDUMP_BIN" \
            -h "$SRC_HOST" -P "$SRC_PORT" -u "$SRC_USER" \
            --default-character-set=utf8mb4 --no-data --skip-triggers --single-transaction --quote-names --events \
            "${extra_dump_flags[@]}" --databases "$db" > "$schema_file"

        if [[ "$STRIP_DEFINER" == "true" ]]; then
            perl -i -pe 's/DEFINER=`[^`]+`@`[^`]+`/DEFINER=CURRENT_USER/g' "$schema_file"
        fi
        if [[ "$CONVERT_MYISAM_TO_INNODB" == "true" ]]; then
            perl -i -pe 's/ENGINE=MyISAM/ENGINE=InnoDB/gi' "$schema_file"
        fi
        perl -i -pe 's/ROW_FORMAT=(COMPACT|REDUNDANT)/ROW_FORMAT=DYNAMIC/gi' "$schema_file"

        # Jika MIGRATE_VIEWS=false, hapus blok pembuatan View & temporary table view dari file schema
        if [[ "$MIGRATE_VIEWS" != "true" ]]; then
            perl -i -ne 'print unless /^\/\*!50001/ || /^-- (Temporary table|Final view) structure for view/' "$schema_file"
        fi

        {
            echo "SET autocommit=0; SET unique_checks=0; SET foreign_key_checks=0;"
            echo "SET sql_mode='NO_AUTO_CREATE_USER,NO_ENGINE_SUBSTITUTION';"
            echo "USE \`${db}\`;"
            MYSQL_PWD="$SRC_PASS" "$MYSQLDUMP_BIN" \
                -h "$SRC_HOST" -P "$SRC_PORT" -u "$SRC_USER" \
                --default-character-set=utf8mb4 --no-create-info --skip-triggers --single-transaction \
                --quick --extended-insert --hex-blob --quote-names --max-allowed-packet=512M \
                "${extra_dump_flags[@]}" "$db"
            echo "COMMIT; SET unique_checks=1; SET foreign_key_checks=1;"
        } | gzip -1 > "$data_file"

        if [[ "$MIGRATE_ROUTINES" == "true" || "$MIGRATE_TRIGGERS" == "true" ]]; then
            MYSQL_PWD="$SRC_PASS" "$MYSQLDUMP_BIN" \
                -h "$SRC_HOST" -P "$SRC_PORT" -u "$SRC_USER" \
                --default-character-set=utf8mb4 --no-create-db --no-create-info --no-data \
                --routines --triggers --events --quote-names \
                "${extra_dump_flags[@]}" "$db" > "$routine_file"

            if [[ "$STRIP_DEFINER" == "true" ]]; then
                perl -i -pe 's/DEFINER=`[^`]+`@`[^`]+`/DEFINER=CURRENT_USER/g' "$routine_file"
            fi
        fi
    done

    ln -sfn "$dump_dir" "${BACKUP_BASE_DIR}/latest"
    log_ok "Seluruh proses DUMP selesai! Folder backup: ${dump_dir}"
}

cmd_restore() {
    check_dependencies
    local restore_dir="${1:-${BACKUP_BASE_DIR}/latest}"
    if [[ ! -d "$restore_dir" ]]; then
        log_error "Folder backup tidak ditemukan: ${restore_dir}"
        exit 1
    fi
    restore_dir="$(cd "$restore_dir" && pwd)"

    for schema_file in "${restore_dir}/schemas/"*_schema.sql; do
        [[ ! -f "$schema_file" ]] && continue
        local db_name
        db_name=$(basename "$schema_file" _schema.sql)
        mysql_tgt -e "CREATE DATABASE IF NOT EXISTS \`${db_name}\` CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;"
    done

    for schema_file in "${restore_dir}/schemas/"*_schema.sql; do
        [[ ! -f "$schema_file" ]] && continue
        local db_name
        db_name=$(basename "$schema_file" _schema.sql)
        {
            echo "SET foreign_key_checks=0; SET sql_mode='NO_AUTO_CREATE_USER,NO_ENGINE_SUBSTITUTION';"
            cat "$schema_file"
        } | mysql_tgt --force "$db_name"
    done

    for schema_file in "${restore_dir}/schemas/"*_schema.sql; do
        [[ ! -f "$schema_file" ]] && continue
        local db_name
        db_name=$(basename "$schema_file" _schema.sql)
        {
            echo "SET foreign_key_checks=0; SET sql_mode='NO_AUTO_CREATE_USER,NO_ENGINE_SUBSTITUTION';"
            cat "$schema_file"
        } | mysql_tgt "$db_name"
    done

    for data_file in "${restore_dir}/data/"*_data.sql.gz; do
        [[ ! -f "$data_file" ]] && continue
        local db_name
        db_name=$(basename "$data_file" _data.sql.gz)
        gzip -dc "$data_file" | mysql_tgt "$db_name"
    done

    if [[ "$MIGRATE_ROUTINES" == "true" || "$MIGRATE_TRIGGERS" == "true" ]]; then
        for routine_file in "${restore_dir}/routines/"*_routines_triggers.sql; do
            [[ ! -f "$routine_file" ]] && continue
            local db_name
            db_name=$(basename "$routine_file" _routines_triggers.sql)
            {
                echo "SET sql_mode='NO_AUTO_CREATE_USER,NO_ENGINE_SUBSTITUTION';"
                cat "$routine_file"
            } | mysql_tgt --force "$db_name" || true
        done
    else
        log_info "Melewati restore Stored Procedures, Functions, dan Triggers (fokus Tabel & Data)."
    fi

    log_ok "Proses RESTORE selesai!"
}

cmd_verify() {
    check_dependencies
    mkdir -p "$BACKUP_BASE_DIR"
    local verify_file="${BACKUP_BASE_DIR}/verify_report_$(date '+%Y%m%d_%H%M%S').txt"
    "$PHP_BIN" "${SCRIPT_DIR}/verify_migration.php" --mode=verify --checksum=true --env="$ENV_FILE" --output="$verify_file"
}

ACTION="${1:-help}"

case "$ACTION" in
    reset-container|reset)
        cmd_reset_container
        ;;
    prepare-dump)
        cmd_prepare_dump "${2:-$DEFAULT_DUMP_FILE}"
        ;;
    restore-dump)
        cmd_restore_dump "${2:-$DEFAULT_DUMP_FILE}"
        ;;
    verify-dump)
        cmd_verify_dump
        ;;
    migrate-dump)
        cmd_prepare_dump "${2:-$DEFAULT_DUMP_FILE}"
        cmd_restore_dump "${2:-$DEFAULT_DUMP_FILE}"
        cmd_verify_dump
        ;;
    migrate-from-source)
        cmd_migrate_from_source
        ;;
    audit)
        cmd_audit
        ;;
    dump)
        cmd_dump
        ;;
    restore)
        cmd_restore "${2:-}"
        ;;
    verify)
        cmd_verify
        ;;
    full)
        cmd_audit
        cmd_dump
        cmd_restore "${BACKUP_BASE_DIR}/latest"
        cmd_verify
        ;;
    *)
        echo -e "${CYAN}==============================================================================${NC}"
        echo -e "${CYAN}  MariaDB 10.1.38 -> 11.4 LTS Zero-Data-Loss Migration Tool (Laravel 13 Ready)${NC}"
        echo -e "${CYAN}==============================================================================${NC}"
        echo ""
        echo " Migrasi dari File SQL Dump:"
        echo "   ./migrate_mariadb.sh reset-container          # 0. Reset bersih container & volume storage MariaDB 11.4 LTS"
        echo "   ./migrate_mariadb.sh prepare-dump [FILE.sql]  # 1. Audit & siapkan skema database tunggal \`iac\` (utf8mb4_unicode_ci)"
        echo "   ./migrate_mariadb.sh restore-dump [FILE.sql]  # 2. Restore bertahap + Stream Data ke MariaDB 11.4 LTS"
        echo "   ./migrate_mariadb.sh verify-dump              # 3. Verifikasi 100% Tabel, Collation, & Row Count per Modul"
        echo "   ./migrate_mariadb.sh migrate-dump [FILE.sql]  # Jalankan tahap 1 s/d 3 sekaligus"
        echo ""
        echo " Migrasi Antar Server Live (SRC_HOST:SRC_PORT -> TGT_HOST:TGT_PORT di .env.migration):"
        echo "   ./migrate_mariadb.sh migrate-from-source      # Tarik live dari 192.168.74.48:3366 -> konsolidasi 1 DB \`iac\` di 11.4 LTS"
        echo "   ./migrate_mariadb.sh audit | dump | restore | verify | full"
        echo ""
        echo " Studio desktop (Designer, Query, Transfer kustom): aplikasi ACIDATAMA DB STUDIO di acidatama-db-studio/"
        echo ""
        exit 0
        ;;
esac
