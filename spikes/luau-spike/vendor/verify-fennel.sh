#!/bin/sh
# Verifies vendor/fennel-1.6.1.lua against its upstream PGP signature
# (fennel-1.6.1.lua.asc, from https://fennel-lang.org/downloads/).
#
# Releases are signed by Phil Hagelberg's key, whose fingerprint is
# published at https://fennel-lang.org/security. The key is fetched
# from the author's own site into a throwaway keyring, and the
# fingerprint is checked before the signature is.
set -eu
FPR=9D13D9426A0814B3373CF5E3D8A8243577A7859F
here=$(cd "$(dirname "$0")" && pwd)
GNUPGHOME=$(mktemp -d)
export GNUPGHOME
trap 'rm -rf "$GNUPGHOME"' EXIT
curl -sSf "https://technomancy.us/$FPR.txt" | gpg --quiet --import
gpg --with-colons --fingerprint "$FPR" | grep -q "^fpr:::::::::$FPR:"
gpg --status-fd 1 --verify "$here/fennel-1.6.1.lua.asc" "$here/fennel-1.6.1.lua" 2>/dev/null |
    grep "^\[GNUPG:\] VALIDSIG $FPR "
echo "fennel-1.6.1.lua: good signature from $FPR"
