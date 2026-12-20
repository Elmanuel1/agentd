#!/bin/sh
# A test CA (ca.pem) and a certificate it signs for `localhost` and `webhook-receiver.test` (server.pem,
# server.key), in $1, for the TLS tests' servers and the webhook receiver. A second call keeps them while both are
# valid for another hour, so the servers share one CA.
set -eu
dir=$1
mkdir -p "$dir"
valid() { [ -f "$1" ] && openssl x509 -checkend 3600 -noout -in "$1" >/dev/null 2>&1; }
covers() {
  san=$(openssl x509 -noout -ext subjectAltName -in "$1" 2>/dev/null) || return 1
  for name in localhost webhook-receiver.test; do
    printf '%s\n' "$san" | tr ', ' '\n\n' | grep -Fqx "DNS:$name" || return 1
  done
}
valid "$dir/ca.pem" && valid "$dir/server.pem" && covers "$dir/server.pem" && exit 0
# A valid CA is kept, so the servers already trusting it keep working; only the certificate is made again.
valid "$dir/ca.pem" || openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj /CN=agentd-test-ca \
  -keyout "$dir/ca.key" -out "$dir/ca.pem" 2>/dev/null
openssl req -newkey rsa:2048 -nodes -subj /CN=localhost -keyout "$dir/server.key" -out "$dir/server.csr" 2>/dev/null
printf 'subjectAltName=DNS:localhost,DNS:webhook-receiver.test\n' > "$dir/server.ext"
openssl x509 -req -in "$dir/server.csr" -CA "$dir/ca.pem" -CAkey "$dir/ca.key" -CAcreateserial -days 2 \
  -extfile "$dir/server.ext" -out "$dir/server.pem" 2>/dev/null
chmod 644 "$dir/server.key"
