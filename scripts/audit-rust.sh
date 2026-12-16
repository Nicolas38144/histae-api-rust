#!/usr/bin/env bash
# The default SQLx facade locks its optional MySQL and SQLite backends.
# Never apply an exception to a package included by any target or feature.
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
graph=$(cargo tree --locked --all-features --target all --prefix none --format '{p}')
[[ -n "$graph" ]] || exit 1
exceptions=()
inactive_driver() {
  local name=$1 version=$2 advisory=$3
  if grep -q "^$name " <<<"$graph"; then
    echo "$name is enabled. No exception for $advisory."
  # An advisory exception applies to the whole lockfile. Refuse it if
  # another version of this driver appears, even on an inactive path.
  elif [[ $(awk -v pkg="\"$name\"" '$1 == "name" && $3 == pkg { getline; print $3 }' Cargo.lock) == "\"$version\"" ]]; then
    echo "::warning::$advisory affects $name $version locked by an inactive SQLx driver. Review on SQLx upgrade."
    exceptions+=(--ignore "$advisory")
  fi
}
inactive_driver libsqlite3-sys 0.30.1 RUSTSEC-2026-0459
inactive_driver rsa 0.9.10 RUSTSEC-2023-0071
cargo audit --file Cargo.lock --deny yanked --deny unsound "${exceptions[@]}"
