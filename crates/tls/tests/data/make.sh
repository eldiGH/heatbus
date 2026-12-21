#!/bin/sh
# Makes the test chains of `heatbus-tls` (run from this directory; needs
# OpenSSL 3 or later). Test keys only: nothing here is trusted anywhere.
#
#   root.der          a self-signed root, P-384
#   intermediate.der  a CA under it, P-384, ECDSA with SHA-384
#   leaf.der          *.example.test under the intermediate, P-256;
#                     its key's scalar in leaf.key (32 bytes)
#   leaf.sec1.der     that key as SEC1; leaf.pkcs8.der, as PKCS#8
#   p384.pkcs8.der    another key, P-384
#   named.der         self-signed with leaf.key, for two names, two addresses
#                     and an e-mail address, until 2050-01-01
#   attacker.der      mallory.test under the intermediate, not a CA
#   forged.der        *.example.test signed by attacker.der's key
#   other-root.der    a root nothing here is under
#   rsa-root.der      not made here: ISRG Root X1 (RSA), from the system trust store
#                     (openssl x509 -outform der), SHA-256 96:BC:EC:06…:08:C6
#
# Valid for ten years from the day they were made (16.12.2026).
set -eu
t=$(mktemp -d)
trap 'rm -rf "$t"' EXIT
key() { openssl genpkey -algorithm EC -pkeyopt "ec_paramgen_curve:$1" -out "$t/$2.pem"; }
ca_ext="basicConstraints=critical,CA:TRUE
keyUsage=critical,keyCertSign,cRLSign"
leaf_ext="basicConstraints=critical,CA:FALSE
keyUsage=critical,digitalSignature
extendedKeyUsage=serverAuth"
printf '%s\n' "$ca_ext" > "$t/ca.ext"

for root in root other-root; do
  key P-384 "$root"
  openssl req -x509 -new -key "$t/$root.pem" -sha384 -days 3650 -subj "/CN=heatbus test $root" \
    -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign,cRLSign" \
    -outform DER -out "$root.der"
done

key P-384 intermediate
openssl req -new -key "$t/intermediate.pem" -subj "/CN=heatbus test intermediate" -out "$t/intermediate.csr"
openssl x509 -req -in "$t/intermediate.csr" -CA root.der -CAform DER -CAkey "$t/root.pem" -sha384 \
  -days 3650 -extfile "$t/ca.ext" -outform DER -out intermediate.der

sign() { # name, subject, SAN, issuer cert, issuer key
  key P-256 "$1"
  printf '%s\nsubjectAltName=%s\n' "$leaf_ext" "$3" > "$t/$1.ext"
  openssl req -new -key "$t/$1.pem" -subj "/CN=$2" -out "$t/$1.csr"
  openssl x509 -req -in "$t/$1.csr" -CA "$4" -CAform DER -CAkey "$5" -sha384 -days 3650 \
    -extfile "$t/$1.ext" -outform DER -out "$1.der"
}
sign leaf '*.example.test' 'DNS:*.example.test' intermediate.der "$t/intermediate.pem"
sign attacker mallory.test DNS:mallory.test intermediate.der "$t/intermediate.pem"
sign forged '*.example.test' 'DNS:*.example.test' attacker.der "$t/attacker.pem"

# The leaf's private scalar: SEC1 DER is 30 77 02 01 01 04 20, then it.
openssl ec -in "$t/leaf.pem" -outform DER 2>/dev/null | tail -c +8 | head -c 32 > leaf.key

openssl ec -in "$t/leaf.pem" -outform DER -out leaf.sec1.der
openssl pkcs8 -topk8 -nocrypt -in "$t/leaf.pem" -outform DER -out leaf.pkcs8.der
openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-384 -outform DER -out p384.pkcs8.der
openssl req -x509 -new -key "$t/leaf.pem" -subj /CN=heatbus.example.test \
  -not_before 20250101000000Z -not_after 20500101000000Z -outform DER -out named.der \
  -addext "subjectAltName=DNS:heatbus.example.test,DNS:heatbus.local,IP:192.0.2.7,IP:2001:db8::7,email:a@example.test"
