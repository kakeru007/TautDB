#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TAURI_DIR="$ROOT/src-tauri"
PW="benchtestpw"
PG_DB="benchdb"
BENCH_SIZES="${BENCH_SIZES:-10000 50000}"

C_MA="tautdb-bench-mariadb"
C_MY="tautdb-bench-mysql"
C_PG="tautdb-bench-pg"

cleanup() {
  echo "==> Membersihkan container benchmark..."
  docker rm -f "$C_MA" "$C_MY" "$C_PG" >/dev/null 2>&1 || true
}
trap cleanup EXIT

cleanup

echo "==> Info Mesin & Toolchain:"
echo "    OS: $(sw_vers -productName 2>/dev/null || uname -s) $(sw_vers -productVersion 2>/dev/null || uname -r) ($(uname -m))"
echo "    CPU: $(sysctl -n machdep.cpu.brand_string 2>/dev/null || nproc) · Cores: $(sysctl -n hw.ncpu 2>/dev/null || nproc)"
echo "    RAM: $(( $(sysctl -n hw.memsize 2>/dev/null || echo 0) / 1073741824 )) GB"
echo "    Rust: $(rustc --version)"

echo "==> Kompilasi binary --release sebelum menyalakan container..."
(cd "$TAURI_DIR" && cargo test --release --offline --locked --lib --no-run)

echo "==> Menjalankan 3 container benchmark (MariaDB 11, MySQL 8.4, PostgreSQL 17)..."
docker run -d --name "$C_MA" -p 127.0.0.1:13317:3306 \
  -e "MARIADB_ROOT_PASSWORD=$PW" -e "MARIADB_DATABASE=bench_init" \
  mariadb:11 \
  --max-allowed-packet=134217728 --performance-schema=OFF --skip-log-bin --innodb-flush-log-at-trx-commit=2 --innodb-use-native-aio=0 --innodb-buffer-pool-size=128M >/dev/null

docker run -d --name "$C_MY" -p 127.0.0.1:13318:3306 \
  -e "MYSQL_ROOT_PASSWORD=$PW" -e "MYSQL_DATABASE=bench_init" \
  mysql:8.4 \
  --max-allowed-packet=134217728 --performance-schema=OFF --skip-log-bin --innodb-flush-log-at-trx-commit=2 --innodb-use-native-aio=0 --innodb-buffer-pool-size=128M >/dev/null

docker run -d --name "$C_PG" -p 127.0.0.1:15433:5432 \
  -e "POSTGRES_PASSWORD=$PW" -e "POSTGRES_DB=$PG_DB" \
  postgres:17-alpine >/dev/null

for _ in $(seq 1 60); do
  if docker exec "$C_MA" mariadb-admin ping -h 127.0.0.1 -uroot "-p$PW" --silent >/dev/null 2>&1; then break; fi
  sleep 1
done
for _ in $(seq 1 60); do
  if docker exec "$C_MY" mysqladmin ping -h 127.0.0.1 -uroot "-p$PW" --silent >/dev/null 2>&1; then break; fi
  sleep 1
done
for _ in $(seq 1 60); do
  if docker exec "$C_PG" pg_isready -h 127.0.0.1 -U postgres -d "$PG_DB" >/dev/null 2>&1; then break; fi
  sleep 1
done

cd "$TAURI_DIR"
for N in $BENCH_SIZES; do
  echo "==> Menjalankan benchmark --release untuk $N baris..."
  ADS_BENCH=1 \
  ADS_BENCH_ROWS="$N" \
  ADS_BENCH_BATCH="${ADS_BENCH_BATCH:-500}" \
  ADS_BENCH_SKIP_CLONE="${ADS_BENCH_SKIP_CLONE:-0}" \
  ADS_MARIADB="127.0.0.1:13317" \
  ADS_MYSQL="127.0.0.1:13318" \
  ADS_PG="127.0.0.1:15433" \
  ADS_PW="$PW" \
  ADS_PG_DB="$PG_DB" \
    cargo test --release --offline --locked --lib it_benchmark_6way_matrix -- --test-threads=1 --nocapture
done
