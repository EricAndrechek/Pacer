#!/bin/sh
# Makes the keys and everything the server has; run.sh runs it in Alpine, whose OpenSSL
# is new enough for ML-DSA. The private keys are OpenSSL's and never leave /keys.
set -eu
apk add --quiet --no-cache openssl

mkdir -p /keys/public /keys/others /site/bad
cd /keys
for folder in public others; do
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
openssl x509 -req -in server.csr -CA ca.crt -CAkey ca.key -days 2 -extfile names -out server.crt 2>/dev/null
chmod -R a+rX /keys

sign_with() {
  keys=$1
  shift
  CORE_UPDATE_ED25519_KEY=$(cat "/keys/$keys/ed25519.pem") \
    CORE_UPDATE_MLDSA65_KEY=$(cat "/keys/$keys/ml-dsa-65.pem") \
    /tools/pacer "$@" --public-keys "/keys/$keys" >/dev/null
}
sign() { sign_with public "$@"; }

cd /site
url=https://updates.test
build() { echo "--build $TARGET=$1"; }
echo 'this is not a program' >broken-0.2.0
{ cat pacer-0.2.0 && echo; } >bad/longer
cp pacer-0.2.0 bad/pacer-0.2.0

# shellcheck disable=SC2046 # several words
{
  sign add --version 0.1.0 --urls $url $(build pacer-0.1.0) --out 1.feed
  sign add --version 0.2.0 --urls $url $(build pacer-0.2.0) --feed 1.feed --out 2.feed
  sign add --version 0.3.0 --urls $url $(build broken-0.2.0) --feed 2.feed --out 3.feed
  sign pull --version 0.3.0 --feed 3.feed --out 4.feed
  sign pull --version 0.2.0 --feed 4.feed --out pulled.feed
  sign add --version 1.9.0 --urls $url/steps $(build pacer-0.2.0) --feed 1.feed --out steps-1.feed
  sign add --version 2.0.0 --minimum 1.9.0 --urls $url $(build pacer-0.2.0) --feed steps-1.feed --out steps.feed

  for how in cut more endless http stall; do
    sign add --version 0.2.0 --urls $url/$how $(build pacer-0.2.0) --out bad/$how.feed
  done
  # The hash of one file at the address of another of the same size.
  sign add --version 0.2.0 --urls $url/bad $(build pacer-0.2.0) --out bad/wrong.feed
  sign add --version 0.2.0 --urls $url $(build broken-0.2.0) --out bad/broken.feed
  sign add --version 0.2.0 --urls $url/nowhere $(build pacer-0.2.0) --out bad/gone.feed
  sign add --version 0.9.0 --urls $url $(build pacer-0.2.0) --out bad/mislabelled.feed
  sign add --version 0.2.0 --urls $url --build linux-riscv64=pacer-0.2.0 --out bad/none.feed
  sign add --channel beta --version 0.2.0 --urls $url $(build pacer-0.2.0) --out bad/beta.feed
  sign_with others add --version 0.2.0 --urls $url $(build pacer-0.2.0) --out bad/others.feed
}
head -c 1000 bad/pacer-0.2.0 >start
{ cat start && printf x && tail -c +1002 pacer-0.2.0; } >bad/pacer-0.2.0
rm start bad/longer
sed '/^ed25519 /d' 2.feed >bad/no-ed25519.feed
sed '/^ml-dsa-65 /d' 2.feed >bad/no-ml-dsa.feed
sed 's/^ed25519 /x /;s/^ml-dsa-65 /ed25519 /;s/^x /ml-dsa-65 /' 2.feed >bad/swapped.feed
sed 's/pacer-0.2.0/pacer-0.1.0/' 2.feed >bad/tampered.feed
printf 'pacer-feed 1\n\n{"releases": [' >bad/json.feed

# OpenSSL finds our signatures good, as docs/update-feed.md says to check them.
sed '1,/^$/d' 2.feed >/tmp/text
for kind in ed25519 ml-dsa-65; do
  sed -n "s/^$kind //p" 2.feed | base64 -d >/tmp/signature
  openssl pkey -in /keys/public/$kind.pem -pubout -out /tmp/key
  openssl pkeyutl -verify -rawin -pubin -inkey /tmp/key -sigfile /tmp/signature -in /tmp/text
done
