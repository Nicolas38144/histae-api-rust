#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
graph=$(cargo tree --locked --all-features --target all --prefix none --format '{p}')
[[ -n "$graph" ]] || exit 1

# Cargo.lock also includes optional drivers. Check the actual feature graph.
if grep -Eq '^(sqlx-mysql|sqlx-sqlite) ' <<<"$graph"; then
  echo "Unexpected SQLx driver enabled. Only PostgreSQL is supported." >&2
  exit 1
fi

cargo audit --file Cargo.lock --deny yanked --deny unsound
