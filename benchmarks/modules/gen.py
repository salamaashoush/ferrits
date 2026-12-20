#!/usr/bin/env python3
"""Generates one module graph twice: as .ts for ferrits and as .mjs for node.

Same file count, same import edges, same statement count per file. The .mjs
half is the .ts half with the types removed, so what the two loaders are being
asked to do is as close as two languages allow.
"""
import os, sys, shutil, random

def gen(root, n, fanout=3, seed=7, style="ts"):
    rng = random.Random(seed)
    ts = os.path.join(root, "ts")
    mj = os.path.join(root, "mjs")
    for d in (ts, mj):
        shutil.rmtree(d, ignore_errors=True)
        os.makedirs(d)
    # A tree of directories, so resolution walks real paths rather than one
    # flat folder: 16 modules per directory.
    def where(i):
        return "d%02d" % (i // 16)
    for i in range(n):
        sub = where(i)
        for d in (ts, mj):
            os.makedirs(os.path.join(d, sub), exist_ok=True)
        # Each module imports from `fanout` strictly-earlier modules, which
        # keeps the graph acyclic without a second pass.
        # `i - 1` always, so importing the last module reaches every one of
        # them; the rest are random shortcuts, which is what gives a real graph
        # its shape rather than a chain's.
        deps = []
        if i:
            deps = [i - 1] + rng.sample(range(i), min(fanout - 1, i))
            deps = sorted(set(deps))
        def rel(j):
            return os.path.relpath(os.path.join(where(j), "m%04d" % j), sub)
        # How the specifier spells the file it names. All three are written by
        # real programs and they do not cost the same to resolve: `.js` is what
        # `tsc` under nodenext requires, `.ts` is what deno, bun and node's own
        # type stripping take, and bare is what CommonJS and every bundler
        # before them accepted.
        suffix = {"ts": ".ts", "js": ".js", "bare": ""}[style]
        imp_ts, imp_mjs, use, call = [], [], [], []
        for j in deps:
            imp_ts.append('import { f%04d, K%04d } from "./%s%s";' % (j, j, rel(j), suffix))
            imp_mjs.append('import { f%04d, K%04d } from "./%s.mjs";' % (j, j, rel(j)))
            use.append("K%04d" % j)
            call.append("f%04d(1)" % j)
        # Only the dependencies' constants, never their functions: a chain of
        # calls one module deep per edge is exponential in the graph's depth,
        # and what that measures is arithmetic rather than loading. The engines
        # spent seven minutes on one 257-module run before this line said
        # `use` instead of `call`.
        body = " + ".join(use) if use else "x * 2"
        # One call per edge, and the callee calls nothing, so the whole program
        # is linear in the edge count however deep the graph is.
        reach = " + ".join(call) if call else "0"
        common = [
            "",
            "export const K%04d = %d;" % (i, i % 97),
            "",
            "export class C%04d {" % i,
        ]
        ts_body = common + [
            "  v: number;",
            "  constructor(v: number) {",
            "    this.v = v;",
            "  }",
            "  scale(by: number): number {",
            "    return this.v * by + K%04d;" % i,
            "  }",
            "}",
            "",
            "export function f%04d(x: number): number {" % i,
            "  const c = new C%04d(x);" % i,
            "  return c.scale(2) + (%s);" % body,
            "}",
            "",
            "export function g%04d(a: number, b: number): number {" % i,
            "  let t = 0;",
            "  for (let k = 0; k < 4; k++) {",
            "    t = t + a * k - b;",
            "  }",
            "  return t + f%04d(a) + (%s);" % (i, reach),
            "}",
        ]
        mjs_body = common + [
            "  constructor(v) {",
            "    this.v = v;",
            "  }",
            "  scale(by) {",
            "    return this.v * by + K%04d;" % i,
            "  }",
            "}",
            "",
            "export function f%04d(x) {" % i,
            "  const c = new C%04d(x);" % i,
            "  return c.scale(2) + (%s);" % body,
            "}",
            "",
            "export function g%04d(a, b) {" % i,
            "  let t = 0;",
            "  for (let k = 0; k < 4; k++) {",
            "    t = t + a * k - b;",
            "  }",
            "  return t + f%04d(a) + (%s);" % (i, reach),
            "}",
        ]
        open(os.path.join(ts, sub, "m%04d.ts" % i), "w").write("\n".join(imp_ts + ts_body) + "\n")
        open(os.path.join(mj, sub, "m%04d.mjs" % i), "w").write("\n".join(imp_mjs + mjs_body) + "\n")
    # The entry imports the last module of each directory, so every module is
    # reachable and the graph has a wide root rather than one chain.
    tops = [n - 1]
    ent_ts = ['import { g%04d } from "./%s/m%04d%s";' % (i, where(i), i, suffix) for i in tops]
    ent_mjs = ['import { g%04d } from "./%s/m%04d.mjs";' % (i, where(i), i) for i in tops]
    tail = ["", "let s = 0;"] + ["s = s + g%04d(%d, %d);" % (i, i % 7, i % 5) for i in tops] + [
        "console.log(s);"]
    open(os.path.join(ts, "main.ts"), "w").write("\n".join(ent_ts + tail) + "\n")
    open(os.path.join(mj, "main.mjs"), "w").write("\n".join(ent_mjs + tail) + "\n")

if __name__ == "__main__":
    gen(sys.argv[1], int(sys.argv[2]), style=sys.argv[3] if len(sys.argv) > 3 else "ts")
