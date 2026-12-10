#!/bin/sh
set -eu
umask 077

bucket=${OBJECT_STORAGE_BUCKET:?Missing bucket}
touch "$RCLONE_CONFIG"

run() {
    stage=$1
    shift
    if ! rclone "$@" --contimeout 5s --timeout 1m --retries 2 >/tmp/storage-migration.log 2>&1; then
        printf 'Storage migration failed during %s. Object names and credentials were omitted.\n' "$stage" >&2
        exit 1
    fi
}

case "${1:-copy}" in
    check-source)
        run 'source listing' lsf "legacy:$bucket" --max-depth 1
        printf 'Legacy private bucket reachable.\n'
        ;;
    copy)
        printf 'Copying the private bucket to RustFS.\n'
        run 'object copy' copy "legacy:$bucket" "target:$bucket" --metadata --ignore-times --transfers 4 --checkers 4
        printf 'Comparing object keys and downloading both copies for verification.\n'
        run 'download verification' check "legacy:$bucket" "target:$bucket" --download --checkers 4
        printf 'RustFS object keys and contents match the legacy bucket.\n'
        ;;
    *) exit 2 ;;
esac
