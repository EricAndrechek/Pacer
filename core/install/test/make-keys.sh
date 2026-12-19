#!/bin/sh
# Makes the keys that sign a feed, unless they are there (a program that trusts them is
# built with them), and new certificates for the server. Runs in Alpine, whose OpenSSL is
# new enough for ML-DSA. The private keys are OpenSSL's and never leave /keys.
set -eu
command -v openssl >/dev/null || apk add --quiet --no-cache openssl
cd /keys
for folder in public others; do
  [ ! -f "$folder/ml-dsa-65.pub" ] || continue
  mkdir -p "$folder"
  openssl genpkey -algorithm ED25519 -out "$folder/ed25519.pem"
  openssl genpkey -algorithm ML-DSA-65 -out "$folder/ml-dsa-65.pem"
  openssl pkey -in "$folder/ed25519.pem" -pubout -outform DER | tail -c 32 >"$folder/ed25519.pub"
  openssl pkey -in "$folder/ml-dsa-65.pem" -pubout -outform DER | tail -c 1952 >"$folder/ml-dsa-65.pub"
done
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 2 -keyout ca.key \
  -out ca.crt -subj '/CN=Pacer test' 2>/dev/null
openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout server.key -out server.csr \
  -subj '/CN=updates.test' 2>/dev/null
printf 'subjectAltName=DNS:updates.test,DNS:hidden.test\n' >names
certificate() {
  openssl x509 -req -in server.csr -CA ca.crt -CAkey ca.key -extfile names "$@" 2>/dev/null
}
certificate -days 2 -out server.crt
# What every certificate looks like to a machine whose clock is far behind.
certificate -not_before 20900101000000Z -not_after 20910101000000Z -out future.crt
chmod -R a+rX /keys
