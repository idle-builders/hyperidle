#!/bin/sh
# Makes the certificates of the test TLS servers, beside this script. They are committed, so run it
# only to change them. The keys protect nothing.
#
# macOS refuses a server certificate that lives over 825 days, unless it begins before July 2019.
# So they begin in January 2019 and end in 2099; `expired.pem` ended a month after it began.
# `openssl ca` is the one command that sets both dates, in LibreSSL too.
set -eu
out=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"

cat >config <<'END'
[ca]
default_ca = test
[test]
database = index
serial = serial
new_certs_dir = .
default_md = sha256
policy = any
unique_subject = no
[any]
commonName = supplied
[req]
distinguished_name = any
[authority]
basicConstraints = critical,CA:TRUE
keyUsage = critical,keyCertSign
[localhost]
subjectAltName = DNS:localhost
extendedKeyUsage = serverAuth
[loopback]
subjectAltName = DNS:localhost,IP:127.0.0.1
extendedKeyUsage = serverAuth
END
: >index
echo 01 >serial
key() { openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out "$1"; }
# sign <name> <common name> <section> <end> <signing options...>
sign() {
	name=$1 subject=$2 section=$3 end=$4
	shift 4
	openssl ca -batch -notext -config config -extensions "$section" \
		-startdate 20190101000000Z -enddate "$end" -in "$name.csr" -out "$out/$name.pem" "$@"
}
request() { openssl req -new -config config -key "$1" -subj "/CN=$2" -out "$3.csr"; }

# The authority the tests trust, and one they do not. Their keys are thrown away.
for name in ca other-ca; do
	key "$name.key"
	request "$name.key" "HyperIdle test $name" "$name"
	sign "$name" "" authority 20990101000000Z -selfsign -keyfile "$name.key"
done

# Every server certificate has this one key.
key "$out/key.pem"
# For `localhost` alone, so that 127.0.0.1 is the wrong name.
for name in localhost loopback expired; do
	section=$name end=20990101000000Z
	[ "$name" != expired ] || section=localhost end=20190201000000Z
	request "$out/key.pem" localhost "$name"
	sign "$name" "" "$section" "$end" -cert "$out/ca.pem" -keyfile ca.key
done
