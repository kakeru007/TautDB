#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TAURI_DIR="$ROOT/src-tauri"
PW="simtestpw"
PG_DB="simdb"

C_MA="tautdb-sim-mariadb"
C_MY="tautdb-sim-mysql"
C_PG="tautdb-sim-pg"

cleanup() {
  echo "==> Membersihkan container simulasi..."
  docker rm -f "$C_MA" "$C_MY" "$C_PG" >/dev/null 2>&1 || true
}
trap cleanup EXIT

cleanup

echo "==> Menjalankan 3 container simulasi (MariaDB 11, MySQL 8.4, PostgreSQL 17)..."
docker run -d --name "$C_MA" -p 127.0.0.1:13307:3306 \
  -e "MARIADB_ROOT_PASSWORD=$PW" -e "MARIADB_DATABASE=sim_init" \
  mariadb:11 \
  --max-allowed-packet=134217728 --performance-schema=OFF --skip-log-bin --innodb-flush-log-at-trx-commit=2 >/dev/null

docker run -d --name "$C_MY" -p 127.0.0.1:13308:3306 \
  -e "MYSQL_ROOT_PASSWORD=$PW" -e "MYSQL_DATABASE=sim_init" \
  mysql:8.4 \
  --max-allowed-packet=134217728 --performance-schema=OFF --skip-log-bin --innodb-flush-log-at-trx-commit=2 >/dev/null

docker run -d --name "$C_PG" -p 127.0.0.1:15432:5432 \
  -e "POSTGRES_PASSWORD=$PW" -e "POSTGRES_DB=$PG_DB" \
  postgres:17-alpine >/dev/null

wait_mariadb() {
  for _ in $(seq 1 60); do
    if docker exec "$C_MA" mariadb-admin ping -h 127.0.0.1 -uroot "-p$PW" --silent >/dev/null 2>&1; then
      return 0
    fi
    sleep 1
  done
  echo "MariaDB container gagal siap." >&2
  return 1
}

wait_mysql() {
  for _ in $(seq 1 60); do
    if docker exec "$C_MY" mysqladmin ping -h 127.0.0.1 -uroot "-p$PW" --silent >/dev/null 2>&1; then
      return 0
    fi
    sleep 1
  done
  echo "MySQL container gagal siap." >&2
  return 1
}

wait_pg() {
  for _ in $(seq 1 60); do
    if docker exec "$C_PG" pg_isready -h 127.0.0.1 -U postgres -d "$PG_DB" >/dev/null 2>&1; then
      return 0
    fi
    sleep 1
  done
  echo "PostgreSQL container gagal siap." >&2
  return 1
}

echo "==> Menunggu server database siap menerima koneksi..."
wait_mariadb
wait_mysql
wait_pg

echo "==> Menjalankan simulasi 6 arah & integrasi lintas engine..."
cd "$TAURI_DIR"
ADS_MARIADB="127.0.0.1:13307" \
ADS_MYSQL="127.0.0.1:13308" \
ADS_PG="127.0.0.1:15432" \
ADS_PW="$PW" \
ADS_PG_DB="$PG_DB" \
  cargo test --offline --locked --lib it_six_way_migration_matrix -- --test-threads=1 --nocapture

ADS_MARIADB="127.0.0.1:13307" \
ADS_MYSQL="127.0.0.1:13308" \
ADS_PG="127.0.0.1:15432" \
ADS_PW="$PW" \
ADS_PG_DB="$PG_DB" \
  cargo test --offline --locked --lib it_xtransfer_cross_engine -- --test-threads=1 --nocapture

ADS_PG="127.0.0.1:15432" \
ADS_PW="$PW" \
ADS_PG_DB="$PG_DB" \
  cargo test --offline --locked --lib it_pg_full_flow -- --test-threads=1 --nocapture
