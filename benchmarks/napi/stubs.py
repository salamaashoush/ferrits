#!/usr/bin/env python3
"""The 161 `napi_*` declarations in the headers, as counting stubs.

The point is not the stubs. It is to watch which of them a published addon
reaches, which neither the headers nor a symbol table say: an addon built by
napi-rs asks the host for the whole table by `dlsym` and calls a fraction of
it, and an addon built the older way imports names it never calls either.

A stub records that it was reached and answers `napi_ok` with the caller's
result untouched, which is the shape that lets a registration run far enough to
name everything it needed. `napi_generic_failure` stops at the first one and
says nothing about the rest.

    stubs.py <include-dir> <implemented.txt> > stubs.c
"""
import os
import re
import sys

inc, impl_file = sys.argv[1], sys.argv[2]
impl = set(open(impl_file).read().split())

src = ""
for h in ("js_native_api.h", "node_api.h"):
    src += open(os.path.join(inc, h)).read()
src = re.sub(r"/\*.*?\*/", " ", src, flags=re.S)
src = re.sub(r"//[^\n]*", " ", src)

decl = re.compile(
    r"NAPI_EXTERN\s+(?P<ret>[A-Za-z_][A-Za-z0-9_ *]*?)\s*"
    r"NAPI_CDECL\s+(?P<name>(?:napi|node_api)_[a-z0-9_]+)\s*\((?P<args>[^;]*?)\)\s*;",
    re.S,
)
fns, seen = [], set()
for m in decl.finditer(src):
    if m.group("name") in seen:
        continue
    seen.add(m.group("name"))
    fns.append((m.group("ret").strip(), m.group("name"), " ".join(m.group("args").split())))

out = sys.stdout
print('#include "shim.h"', file=out)
print("#include <stdio.h>", file=out)
print("\nstatic const char *const NAMES[] = {", file=out)
for _, n, _ in fns:
    print(f'  "{n}",', file=out)
print("};", file=out)
print(f"enum {{ NAPI_N = {len(fns)} }};", file=out)
print("int napi_hits[NAPI_N];", file=out)
print("const char *const *napi_names = NAMES;", file=out)
print(f"int napi_count = NAPI_N;\n", file=out)

for i, (ret, name, args) in enumerate(fns):
    if name in impl:
        print(f"// {name}: mini.c has it", file=out)
        continue
    params = [a.strip() for a in args.split(",")] if args.strip() else []
    print(f"{ret} {name}({', '.join(params) if params else 'void'}) {{", file=out)
    for p in params:
        nm = re.split(r"[ *]", p.strip())[-1]
        if nm and nm != "void":
            print(f"  (void){nm};", file=out)
    print(f"  napi_hits[{i}]++;", file=out)
    print(f'  if (napi_trace) fprintf(stderr, "  stub {name}\\n");', file=out)
    if ret.startswith("NAPI_NO_RETURN"):
        print("  abort();", file=out)
    elif ret.replace("NAPI_NO_RETURN", "").strip() != "void":
        print("  return napi_ok;", file=out)
    print("}", file=out)

print(f"// {len(fns)} declared, {len(fns) - len(impl)} stubbed", file=sys.stderr)
