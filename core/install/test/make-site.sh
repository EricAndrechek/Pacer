#!/bin/sh
# Makes everything the server has, and the keys; run.sh and real.sh run it in Alpine, whose
# OpenSSL is new enough for ML-DSA.
set -eu
apk add --quiet --no-cache openssl

sh /test/make-keys.sh
mkdir -p /site/bad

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

# The tool signs nothing that is over already, so this is signed by hand.
sed '1,/^$/d' 2.feed | sed 's/"expires": [0-9]*/"expires": 1700000000000/' >/tmp/text
grep -q '"expires": 1700000000000' /tmp/text
{
  echo 'pacer-feed 1'
  for kind in ed25519 ml-dsa-65; do
    openssl pkeyutl -sign -rawin -inkey /keys/public/$kind.pem -in /tmp/text -out /tmp/signature
    echo "$kind $(base64 -w 0 </tmp/signature)"
  done
  echo
  cat /tmp/text
} >bad/expired.feed

# OpenSSL finds our signatures good, as docs/update-feed.md says to check them.
sed '1,/^$/d' 2.feed >/tmp/text
for kind in ed25519 ml-dsa-65; do
  sed -n "s/^$kind //p" 2.feed | base64 -d >/tmp/signature
  openssl pkey -in /keys/public/$kind.pem -pubout -out /tmp/key
  openssl pkeyutl -verify -rawin -pubin -inkey /tmp/key -sigfile /tmp/signature -in /tmp/text
done
