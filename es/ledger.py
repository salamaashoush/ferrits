#!/usr/bin/env python3
"""The ECMAScript surface, measured by asking the compiler rather than grepping it.

`crates/tsllvm/src/api/` is not the whole surface, so a diff against it reports gaps that are
not there. `Array.prototype.map`, `reduce`, `find`, `flat` and `flatMap` are
built with no row in the table, because their result type comes from a
callback; `Math.PI` and its siblings are constants in `crates/tsllvm/src/build/`; the global
functions sit under the `""` surface. A grep says all of those are missing and
every one of them works.

The oracle that cannot be wrong about this is the compiler. So: enumerate the
surface out of the engines, write one probe program per member, run
`tsllvm check` over it, and read the answer. `es/verdicts.py` is what the
answers mean, `es/probes.py` is how a probe is written, `es/editions.py` is
which proposal a member came from, and `es/report.py` is the document.

Each surface is asked about before its members are, because a type that does
not exist here answers for all of them at once: `Temporal.Duration.prototype`
has 40 members and one reason, and counting that reason 40 times as missing
members would bury the ones that really are.

Writes `es/LEDGER.md`. Run it with `just ledger`.
"""

import json
import os
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import editions
import probes
import report
import sync
import verdicts

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BIN = os.environ.get("TSLLVM", os.path.join(ROOT, "target/release/tsllvm"))
SURFACE = os.path.join(ROOT, "es/surface.mjs")
OUT = os.path.join(ROOT, "es/LEDGER.md")

# How many times a probe may be rewritten from the error the last one got.
# Two settles almost everything; the arity round and the type round.
ROUNDS = 2


def enumerate_surface():
    """Every member the engines here have, unioned, and which engines had it."""
    engines, members = [], {}
    for cmd in (["node"], ["bun"]):
        try:
            r = subprocess.run(cmd + [SURFACE], capture_output=True, text=True, timeout=120)
        except (FileNotFoundError, subprocess.TimeoutExpired):
            continue
        if r.returncode != 0:
            continue
        d = json.loads(r.stdout)
        engines.append(d["engine"])
        for m in d["members"]:
            entry = members.setdefault((m["surface"], m["name"]),
                                       dict(m, engines=[]))
            entry["engines"].append(d["engine"].split()[0])
    return engines, members


def check_surfaces(check, surfaces):
    """Which surfaces exist here at all, and the reason where one does not."""
    def one(surface):
        src = probes.surface_probe(surface)
        if src is None:
            return surface, None
        ok, text = check(src)
        if ok:
            return surface, None
        # What the failure speaks for depends on which probe it was.
        #
        # A prototype surface's probe builds its receiver, so any failure at
        # all means no member of it can be reached: the reason belongs to the
        # type and is reported once. `Temporal.PlainDate.prototype` is why this
        # is not just `no-type`. Declaring `Temporal.PlainDate` as a surface
        # made `new Temporal.PlainDate(...)` answer "declared and not built"
        # rather than "unknown class", and 49 of `ZonedDateTime`'s members
        # stopped being attributed to their absent type and started counting as
        # members nobody had declared.
        #
        # A static surface's probe calls a member that cannot exist, so only a
        # `no-type` answer is about the surface. `undeclared` there is the
        # surface saying it is present and has never heard of that one, which
        # is exactly what was asked.
        if surface in probes.RECEIVERS:
            return surface, verdicts.first_error(text)
        if verdicts.classify(text) != "no-type":
            return surface, None
        return surface, verdicts.first_error(text)

    out = {}
    with ThreadPoolExecutor(max_workers=_workers()) as pool:
        for surface, why in pool.map(one, sorted(surfaces)):
            out[surface] = why
    return out


def check_member(check, surface, name, kind, symbol):
    """One member, probed until it answers or the rounds run out."""
    if symbol:
        return _symbol_member(check, surface, name)

    target = probes.target_of(surface, name)
    if target is None:
        return "unclear", "no probe could be written for this name"

    best, why = None, ""

    if kind in ("value", "accessor"):
        ok, text = check(probes.read_source(target))
        if ok:
            return "built", ""
        best, why = verdicts.classify(text), verdicts.first_error(text)
        if best == "declared":
            return best, why
        if kind == "value":
            return best, why

    tried = []
    pending = probes.first_round(surface, name, kind)
    for _ in range(ROUNDS + 1):
        if not pending:
            break
        last_error = ""
        for args in pending:
            ok, text = check(next(probes.call_sources(target, [args])))
            if ok:
                return "built", ""
            tried.append(args)
            verdict = verdicts.classify(text)
            if verdicts.better(best, verdict) != best:
                best, why = verdict, verdicts.first_error(text)
            if verdict == "declared":
                return best, why
            if verdict == "unclear":
                last_error = text
        pending = probes.next_round(surface, last_error, tried) if last_error else []

    return best or "unclear", why


def _symbol_member(check, surface, name):
    """A well-known symbol, read rather than called.

    The protocol behind one is a separate question this does not ask: `for...of`
    works here without `Array.prototype[Symbol.iterator]` being a member anyone
    can name, and conflating the two would report a working language feature as
    a hole.
    """
    inner = name[len("Symbol("):-1] if name.startswith("Symbol(") else name
    if surface == "Symbol":
        src = f"const v = {inner};\nconsole.log(typeof v);\n"
    else:
        recv = probes.RECEIVERS.get(surface)
        if recv is None:
            return "unclear", "no probe could be written for this shape"
        src = f"const v = ({recv})[{inner}];\nconsole.log(typeof v);\n"
    ok, text = check(src)
    if ok:
        return "built", ""
    return verdicts.classify(text), verdicts.first_error(text)


def check_syntax(check):
    """The proposals whose language half is syntax, which no member probe sees."""
    out = {}
    for proposal, cases in editions.SYNTAX.items():
        rows = []
        for name, src in cases:
            ok, text = check(src)
            rows.append((name, "built" if ok else verdicts.classify(text),
                         "" if ok else verdicts.first_error(text)))
        out[proposal] = rows
    return out


def _workers():
    return min(os.cpu_count() or 4, 16)


def main():
    if not os.path.exists(BIN):
        sys.exit(f"no {BIN}: run `just build`")
    check = verdicts.Checker(BIN)

    engines, members = enumerate_surface()
    if not engines:
        sys.exit("no engine could enumerate the surface: need node or bun")

    absent = check_surfaces(check, {s for s, _ in members})

    def one(item):
        (surface, name), m = item
        # A surface that does not exist answers for every member on it, and
        # says so once rather than as many times as it has members.
        if absent.get(surface):
            return (surface, name), ("no-type", absent[surface])
        return (surface, name), check_member(
            check, surface, name, m["kind"], m.get("symbol", False))

    results = {}
    with ThreadPoolExecutor(max_workers=_workers()) as pool:
        for key, verdict in pool.map(one, sorted(members.items())):
            results[key] = verdict

    counts = report.write(OUT, engines, members, results, check_syntax(check))
    print(f"{sum(counts.values())} members: {report.counts_line(counts)}")
    print(f"wrote {os.path.relpath(OUT, ROOT)}")

    # The two documents that quote these numbers get them written rather than
    # copied. A count someone typed is a count that goes stale.
    totals = report.edition_totals(members, results)
    for doc in ("NEXT-ES2027.md", "ROADMAP.md"):
        path = os.path.join(ROOT, doc)
        if sync.into(path, counts, totals):
            print(f"wrote the counts into {doc}")


if __name__ == "__main__":
    main()
