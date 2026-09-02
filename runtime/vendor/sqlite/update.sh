#!/usr/bin/env bash
# Regenerates the amalgamation beside this script.
#
# The prebuilt zip sqlite.org publishes will not do. Two of the defines below
# only take effect while the parser is being generated, so a build that sets
# them against a prebuilt `sqlite3.c` compiles clean and answers a syntax
# error at the first statement that uses one.
#
#     ./update.sh 3530400 2026
set -euo pipefail

[ $# -eq 2 ] || { echo "usage: $0 <version, as 3530400> <year>" >&2; exit 1; }
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
cd "$tmp"

curl -sSLO "https://sqlite.org/$2/sqlite-src-$1.zip"
unzip -q "sqlite-src-$1.zip"
cd "sqlite-src-$1"

# `configure` needs no tcl: it builds jimsh out of autosetup/ and the
# amalgamation tools run under that.
./configure CFLAGS="-DSQLITE_ENABLE_UPDATE_DELETE_LIMIT=1 -DSQLITE_ENABLE_COLUMN_METADATA=1" >/dev/null
make sqlite3.c >/dev/null

cp sqlite3.c sqlite3.h sqlite3ext.h "$here/"
cp LICENSE.md "$here/"
