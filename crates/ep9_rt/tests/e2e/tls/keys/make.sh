#!/usr/bin/env bash
# Makes the keys and certificates of the tests (OpenSSL 3 or newer). They are for tests only: nothing trusts them.
# Run it in this folder. The files are in the repository, so no test needs OpenSSL.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")"
days=36500
rsa() { openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out "$1" 2>/dev/null; }
ec() { openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out "$1" 2>/dev/null; }
# leaf <name> <subject> <extensions> [more flags]
leaf() {
  local name=$1 subject=$2 extensions=$3; shift 3
  openssl req -new -key "$name.key" -subj "$subject" -out "$name.csr"
  printf '%s\n' "$extensions" > ext.cnf
  openssl x509 -req -in "$name.csr" -CA ca.crt -CAkey ca.key -set_serial "0x$(printf '%s' "$name" | shasum | cut -c1-16)" \
    -extfile ext.cnf -out "$name.crt" "$@" 2>/dev/null
  rm -f "$name.csr" ext.cnf
}
rsa ca.key
openssl req -x509 -new -key ca.key -days $days -subj "/C=XX/O=ep9 tests/CN=ep9 test CA" \
  -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign,cRLSign" -out ca.crt
rsa rsa.key
leaf rsa "/C=XX/O=ep9 tests/CN=localhost" "subjectAltName=DNS:localhost,DNS:*.ep9.example,IP:127.0.0.1,IP:::1,URI:https://ep9.example/a
extendedKeyUsage=serverAuth,clientAuth" -days $days
ec ec.key
leaf ec "/C=XX/O=ep9 tests/CN=ec.ep9.example" "subjectAltName=DNS:ec.ep9.example,DNS:localhost" -days $days
ec client.key
leaf client "/C=XX/O=ep9 tests/CN=a client" "extendedKeyUsage=clientAuth" -days $days
ec expired.key
leaf expired "/C=XX/O=ep9 tests/CN=localhost" "subjectAltName=DNS:localhost" -not_before 20200101000000Z -not_after 20210101000000Z
ec self.key
openssl req -x509 -new -key self.key -days $days -subj "/CN=localhost" -addext "subjectAltName=DNS:localhost" -out self.crt
# A certificate of version 1, as many of node's own test files are.
ec v1.key
openssl req -x509 -x509v1 -new -key v1.key -subj "/CN=localhost" -CA ca.crt -CAkey ca.key -set_serial 7 -days $days -out v1.crt
openssl pkey -in ec.key -aes-256-cbc -passout pass:secret -out ec-locked.key
openssl pkcs12 -export -inkey rsa.key -in rsa.crt -certfile ca.crt -passout pass:secret -out rsa.pfx
# What is too weak for the security level 2 of OpenSSL: a signature with SHA-1, and an authority with a key of 1024 bits.
ec sha1.key
leaf sha1 "/C=XX/O=ep9 tests/CN=localhost" "subjectAltName=DNS:localhost" -days $days -sha1
openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:1024 -out small-ca.key 2>/dev/null
leaf small-ca "/C=XX/O=ep9 tests/CN=a small CA" "basicConstraints=critical,CA:TRUE
keyUsage=critical,keyCertSign" -days $days
ec small.key
openssl req -x509 -new -sha256 -key small.key -subj "/CN=localhost" -addext "basicConstraints=CA:FALSE" -addext "subjectAltName=DNS:localhost" \
  -CA small-ca.crt -CAkey small-ca.key -set_serial 8 -days $days -out small.crt 2>/dev/null
cat small-ca.crt >> small.crt
rm small-ca.key small-ca.crt
