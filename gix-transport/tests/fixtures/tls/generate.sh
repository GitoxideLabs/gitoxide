#!/usr/bin/env bash
set -eu -o pipefail

# Regenerate the TLS test certificates in this directory with OpenSSL.
#
# `ca.pem` is a test-only certificate authority that no platform trusts. It signs
# `server.pem`, whose key is `server.key`, for `127.0.0.1` and `localhost`. Tests
# serve HTTPS with that certificate to check certificate verification: a client
# given `ca.pem` as its CA bundle accepts the server, and a client using the
# platform's certificate store rejects it. `unrelated-ca.pem` supplies the
# Linux platform verifier with a separate trust root for the rejection tests.
# ECDSA P-384 keys keep the files small. The certificates are valid for 100
# years, so they need no routine renewal.

cd -- "$(dirname -- "$0")"
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT

openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-384 -out "$tmp/ca.key"
openssl req -x509 -new -key "$tmp/ca.key" -sha384 -days 36525 \
    -subj '/CN=gix-transport test CA' \
    -addext 'basicConstraints=critical,CA:TRUE' \
    -addext 'keyUsage=critical,keyCertSign,cRLSign' \
    -out ca.pem

openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-384 -out server.key
openssl req -new -key server.key -subj '/CN=localhost' -out "$tmp/server.csr"
cat >"$tmp/server.ext" <<'EOF'
basicConstraints=critical,CA:FALSE
keyUsage=critical,digitalSignature
extendedKeyUsage=serverAuth
subjectAltName=IP:127.0.0.1,DNS:localhost
EOF
openssl x509 -req -in "$tmp/server.csr" -CA ca.pem -CAkey "$tmp/ca.key" -CAcreateserial \
    -CAserial "$tmp/ca.srl" -sha384 -days 36525 -extfile "$tmp/server.ext" -out server.pem

openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-384 -nodes \
    -keyout "$tmp/unrelated-ca.key" -sha384 -days 36525 \
    -subj '/CN=gix-transport unrelated test CA' \
    -addext 'basicConstraints=critical,CA:TRUE' \
    -addext 'keyUsage=critical,keyCertSign,cRLSign' \
    -out unrelated-ca.pem
