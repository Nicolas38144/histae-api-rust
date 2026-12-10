#!/bin/sh
set -eu

: "${VALKEY_PASSWORD:?Valkey requires a password}"
umask 077

acl_file=/run/valkey/users.acl
acl_rules=$(cat /etc/valkey/histae-users.acl)
password_digest=$(printf '%s' "$VALKEY_PASSWORD" | sha256sum)
printf '%s #%s\n' "$acl_rules" "${password_digest%% *}" > "$acl_file"
chown valkey:valkey "$acl_file"

unset VALKEY_PASSWORD VALKEYCLI_AUTH
exec /usr/local/bin/docker-entrypoint.sh valkey-server /etc/valkey/histae.conf --aclfile "$acl_file"
