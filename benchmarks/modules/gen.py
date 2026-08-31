#!/usr/bin/env python3
"""Generates one module graph twice: as .ts for tsllvm and as .mjs for node.

Same file count, same import edges, same statement count per file. The .mjs
half is the .ts half with the types removed, so what the two loaders are being
asked to do is as close as two languages allow.
"""
import os, sys, shutil, random

def gen(root, n, fanout=3, seed=7):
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
        imp_ts, imp_mjs, use = [], [], []
        for j in deps:
            imp_ts.append('import { f%04d, K%04d } from "./%s.ts";' % (j, j, rel(j)))
            imp_mjs.append('import { f%04d, K%04d } from "./%s.mjs";' % (j, j, rel(j)))
            use.append("f%04d(x) + K%04d" % (j, j))
        body = " + ".join(use) if use else "x * 2"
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
            "  return t + f%04d(a);" % i,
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
            "  return t + f%04d(a);" % i,
            "}",
        ]
        open(os.path.join(ts, sub, "m%04d.ts" % i), "w").write("\n".join(imp_ts + ts_body) + "\n")
        open(os.path.join(mj, sub, "m%04d.mjs" % i), "w").write("\n".join(imp_mjs + mjs_body) + "\n")
    # The entry imports the last module of each directory, so every module is
    # reachable and the graph has a wide root rather than one chain.
    tops = [n - 1]
    ent_ts = ['import { g%04d } from "./%s/m%04d.ts";' % (i, where(i), i) for i in tops]
    ent_mjs = ['import { g%04d } from "./%s/m%04d.mjs";' % (i, where(i), i) for i in tops]
    tail = ["", "let s = 0;"] + ["s = s + g%04d(%d, %d);" % (i, i % 7, i % 5) for i in tops] + [
        "console.log(s);"]
    open(os.path.join(ts, "main.ts"), "w").write("\n".join(ent_ts + tail) + "\n")
    open(os.path.join(mj, "main.mjs"), "w").write("\n".join(ent_mjs + tail) + "\n")

if __name__ == "__main__":
    gen(sys.argv[1], int(sys.argv[2]))
