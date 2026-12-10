#!/bin/sh
set -eu
umask 077

fail() {
    printf 'RustFS bootstrap failed: %s\n' "$1" >&2
    exit 1
}

quiet() {
    stage=$1
    shift
    "$@" >/dev/null 2>&1 || fail "$stage"
}

root_access=${RUSTFS_ACCESS_KEY:-}
root_secret=${RUSTFS_SECRET_KEY:-}
if [ -n "${RUSTFS_ACCESS_KEY_FILE:-}" ]; then
    root_access=$(cat "$RUSTFS_ACCESS_KEY_FILE") || fail 'read root access key'
fi
if [ -n "${RUSTFS_SECRET_KEY_FILE:-}" ]; then
    root_secret=$(cat "$RUSTFS_SECRET_KEY_FILE") || fail 'read root secret key'
fi

bucket=${OBJECT_STORAGE_BUCKET:?Missing bucket}
access=${OBJECT_STORAGE_ACCESS_KEY:?Missing application access key}
secret=${OBJECT_STORAGE_SECRET_KEY:?Missing application secret key}
region=${OBJECT_STORAGE_REGION:-us-east-1}
case "$bucket" in
    ''|*[!a-z0-9.-]*) fail 'invalid bucket name' ;;
esac
[ "${#root_access}" -ge 3 ] && [ "${#root_secret}" -ge 32 ] || fail 'missing root credentials'
[ "$root_access" != "$access" ] && [ "$root_secret" != "$secret" ] || fail 'root and application credentials must be distinct'

quiet 'configure administrator' rc alias set admin "${RUSTFS_BOOTSTRAP_ENDPOINT:-http://rustfs:9000}" "$root_access" "$root_secret" --region "$region" --bucket-lookup path
quiet 'create bucket' rc bucket create --ignore-existing "admin/$bucket"
quiet 'disable anonymous access' rc bucket anonymous set private "admin/$bucket"

jq -n --arg bucket "arn:aws:s3:::$bucket" '{
  Version: "2012-10-17",
  Statement: [
    {Effect: "Allow", Action: ["s3:GetBucketLocation", "s3:ListBucket"], Resource: [$bucket]},
    {Effect: "Allow", Action: ["s3:GetObject", "s3:PutObject", "s3:DeleteObject"], Resource: [$bucket + "/*"]}
  ]
}' >/tmp/histae-bucket-policy.json
policy="histae-$bucket"
quiet 'create application policy' rc admin policy create admin "$policy" /tmp/histae-bucket-policy.json
quiet 'create application user' rc admin user add admin "$access" "$secret"
quiet 'attach application policy' rc admin policy attach admin "$policy" --user "$access"
printf 'RustFS private bucket and application identity configured.\n'
