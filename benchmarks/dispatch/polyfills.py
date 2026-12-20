#!/usr/bin/env python3
"""What a real dependency tree does to the prototypes and to the global object.

The loader already folds `typeof X`, `"X" in globalThis` and `globalThis.X` at
compile time, so a cross-runtime branch costs a program nothing on a target
that is not the one it names. A polyfill asks the same question for a different
reason, and whether dropping its body is worth building depends on how often
one fires. That is a number, so this counts it.

    ./benchmarks/dispatch/polyfills.py <node_modules> [api.json]

Comments are stripped before anything is counted: every match in `axios` for
`Object.prototype.<x> = ` is prose warning about prototype pollution, and a
scan that reports thirteen of those has measured its own regex.

What the counts mean, in the order they are printed:

  own class    `X.prototype.m = ...` where `X` is not a builtin. This is a
               class written the ES5 way, not an open world: a package
               declaring its own methods. It is the overwhelming majority.
  builtin      `X.prototype.m = ...` where `X` is one. This is the case the
               contract has to answer for.
  core-js      `$({ target: 'X', proto: true }, { m: ... })`, which is how the
               one library built for this does it and which no `.prototype.`
               scan sees.
  global       `globalThis.X = `, and the `global`, `self` and `window`
               spellings of it.
"""
import json, re, sys, pathlib

BUILTIN = {
    "String", "Array", "Object", "Number", "Date", "Promise", "Function",
    "RegExp", "Error", "Boolean", "Symbol", "Map", "Set", "WeakMap", "WeakSet",
    "ArrayBuffer", "DataView", "TypeError", "RangeError", "SyntaxError",
    "Uint8Array", "Int8Array", "Uint16Array", "Int16Array", "Uint32Array",
    "Int32Array", "Float32Array", "Float64Array", "BigInt", "JSON", "Math",
}
# The surface in `crates/ferrits/src/api/` a builtin's instance members are declared on.
SURFACE = {b: f"{b}.prototype" for b in BUILTIN}

BLOCK = re.compile(r"/\*.*?\*/", re.S)
LINE = re.compile(r"^\s*(//|\*|/\*).*$", re.M)
PROTO = re.compile(r"\b([A-Za-z_$][\w$]*)\.prototype\.([\w$]+)\s*=(?!=)")
DEFPROP = re.compile(r"\bObject\.define(?:Propert(?:y|ies))\s*\(\s*([A-Za-z_$][\w$]*)\.prototype\b")
ASSIGN = re.compile(r"\bObject\.assign\s*\(\s*([A-Za-z_$][\w$]*)\.prototype\b")
# `self` and `window` are excluded on purpose. `var self = this` is one of the
# oldest idioms in JavaScript and it puts 700 assignments to an ordinary local
# into any scan that counts them, which is a measurement of the regex.
GLOBAL = re.compile(r"\b(globalThis|global)\.([\w$]+)\s*=(?!=)")
# core-js: `$({ target: 'Array', proto: true, ... }, { at: function () {} })`
COREJS = re.compile(r"target:\s*'([\w.%]+)'[^}]*?proto:\s*true", re.S)
COREJS_MEMBERS = re.compile(r"\}\s*,\s*\{(.*?)\n\}\)", re.S)


def strip(src):
    return LINE.sub("", BLOCK.sub("", src))


def crate_global(name, api):
    """Whether the name written to the global object is one this compiler has.

    A write to a name it does not have is not a polyfill of anything: it is a
    program using the global object as storage, which is item 5 of the design
    rather than this one.
    """
    return any(name in api.get(s, {}) for s in ("globalThis", "globals")) or name in {
        "fetch", "Response", "Request", "Headers", "URL", "URLSearchParams",
        "TextEncoder", "TextDecoder", "AbortController", "AbortSignal",
        "queueMicrotask", "structuredClone", "atob", "btoa", "crypto",
        "performance", "setTimeout", "setInterval", "console", "process",
    }


def main():
    root = pathlib.Path(sys.argv[1])
    api = json.loads(pathlib.Path(sys.argv[2]).read_text()) if len(sys.argv) > 2 else {}
    files = [p for e in ("*.js", "*.mjs", "*.cjs") for p in root.rglob(e)]

    own, builtin, corejs, glob = [], [], [], []
    for p in files:
        try:
            src = strip(p.read_text(errors="replace"))
        except OSError:
            continue
        rel = str(p.relative_to(root))
        for recv, m in PROTO.findall(src):
            (builtin if recv in BUILTIN else own).append((rel, recv, m))
        for pat in (DEFPROP, ASSIGN):
            for recv in pat.findall(src):
                if recv in BUILTIN:
                    builtin.append((rel, recv, "*"))
                else:
                    own.append((rel, recv, "*"))
        for how, m in GLOBAL.findall(src):
            glob.append((rel, how, m))
        for tgt in COREJS.findall(src):
            corejs.append((rel, tgt))

    def have(recv, m):
        s = api.get(SURFACE.get(recv, recv), {})
        return s.get(m) == "built"

    print(f"files scanned            {len(files)}")
    print(f"packages                 "
          f"{len({p.relative_to(root).parts[0] for p in files})}")
    print()
    print(f"prototype writes         {len(own) + len(builtin)}")
    print(f"  to a package's own     {len(own)}")
    print(f"  to a builtin           {len(builtin)}")
    hit = [x for x in builtin if have(x[1], x[2])]
    print(f"    already built here   {len(hit)}")
    print(f"core-js proto exports    {len(corejs)}")
    print(f"globalThis writes        {len(glob)}")
    for how in ("globalThis", "global"):
        print(f"  spelled {how:<14} {sum(1 for x in glob if x[1] == how)}")
    known = [x for x in glob if crate_global(x[2], api)]
    print(f"  a name this compiler   {len(known)}")
    print()
    print("every write to a builtin prototype, in full:")
    for rel, recv, m in sorted(set(builtin)):
        print(f"  {'built' if have(recv, m) else '-    '}  {recv}.prototype.{m}"
              f"{' ' * max(1, 34 - len(recv) - len(m))}{rel}")
    print()
    print("the twelve names written to the global object most often:")
    seen = {}
    for _, _, m in glob:
        seen[m] = seen.get(m, 0) + 1
    for m, n in sorted(seen.items(), key=lambda kv: -kv[1])[:12]:
        print(f"  {n:5}  {m}")


main()
