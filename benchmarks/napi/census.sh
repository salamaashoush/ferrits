#!/usr/bin/env bash
# Every `.node` file on this machine, and which of them is a Node-API addon.
#
# Two things make the obvious answer wrong. `nm -uD` reads ELF, so a Mach-O or
# a Windows `.node` answers nothing through it and looks like a V8 addon; and
# napi-rs's `dyn-symbols` builds resolve the whole table with `dlsym` at load,
# so they import no `napi_*` symbol at all and look like one too. Half of the
# x86-64 addons here are that second kind.
set -u
out=${1:-/tmp/napi-census}
mkdir -p "$out"
find ~ -name '*.node' -type f 2>/dev/null | sort > "$out/files.txt"

syms() {
  case "$(file -b "$1")" in
    ELF*)     nm -uD "$1" 2>/dev/null | awk '{print $NF}' ;;
    Mach-O*)  llvm-nm -u "$1" 2>/dev/null | sed 's/^_//' ;;
    PE32*)    llvm-readobj --coff-imports "$1" 2>/dev/null |
                sed -n 's/^ *Symbol: \([a-z_0-9]*\).*/\1/p' ;;
  esac
}

: > "$out/per-file.tsv"
while read -r f; do
  kind=$(file -b "$f" | cut -c1-40)
  imported=$(syms "$f" | grep -cE '^(napi_|node_api_)' || true)
  # What a `dyn-symbols` build asks for by name rather than by relocation.
  # Unanchored: napi-rs stores the table as one run-on blob, so the names do
  # not sit on lines of their own.
  named=$(strings -a "$f" | grep -oE '(napi|node_api)_[a-z0-9_]+' | sort -u | wc -l)
  v8=$(syms "$f" | grep -c '^_ZN\{0,1\}K\{0,1\}2v8' || true)
  printf '%s\t%s\t%s\t%s\t%s\n' "$imported" "$named" "$v8" "$kind" "$f" >> "$out/per-file.tsv"
done < "$out/files.txt"

awk -F'\t' '
  { total++ }
  $4 ~ /^ELF/ && $4 ~ /x86-64/ { x64++; if ($1 > 0) linked++; else if ($2 > 20) dyn++; if ($3 > 0) v8++ }
  END {
    printf "%d .node paths\n", total
    printf "  %d are x86-64 ELF, which is what this machine could load\n", x64
    printf "    %d import napi symbols\n", linked
    printf "    %d resolve them with dlsym instead\n", dyn
    printf "    %d reference V8 directly and never can be loaded\n", v8
  }' "$out/per-file.tsv"
echo "per-file detail in $out/per-file.tsv"
