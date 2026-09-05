"""The programs the ledger compiles, one per member.

A probe has to reach a member the way a program would: with a receiver of the
right type and arguments the checker will accept. Guessing those blindly leaves
most members answering "wrong argument", which says nothing about whether the
member is built.

So the guessing is a loop rather than a table. The first round tries prefixes of
a palette; after that the compiler's own error is read and the probe rewritten
from it, because the message names the type it wanted. `expected `number[]`,
found `number`` is enough to write the next probe, and two rounds of that settle
almost everything.
"""

import re

# What a probe calls a prototype member on. A surface absent from here is a
# static one and is named directly.
RECEIVERS = {
    "Object.prototype": "({ a: 1 })",
    "Function.prototype": "((x: number) => x)",
    "Boolean.prototype": "true",
    "Symbol.prototype": 'Symbol("s")',
    "Number.prototype": "(1)",
    "BigInt.prototype": "(1n)",
    "Date.prototype": "new Date(0)",
    "String.prototype": '"abc"',
    # Annotated, and that is the point rather than a detail. A regexp literal
    # with no annotation is `Ty::Regex`, a pattern the builder compiles where it
    # is written; `Ty::RegExp` is one held in a variable and is the only one of
    # the two with a surface. Both print as `RegExp`, so the unannotated probe
    # reported nine built accessors as members nobody had declared and this
    # ledger's first answer for them was wrong.
    "RegExp.prototype": "(/ab+c/gi as RegExp)",
    "Array.prototype": "[1, 2, 3]",
    "Map.prototype": "new Map<string, number>()",
    "Set.prototype": "new Set<number>()",
    "WeakMap.prototype": "new WeakMap<object, number>()",
    "WeakSet.prototype": "new WeakSet<object>()",
    "WeakRef.prototype": "new WeakRef({ a: 1 })",
    "FinalizationRegistry.prototype": "new FinalizationRegistry<number>(() => {})",
    "ArrayBuffer.prototype": "new ArrayBuffer(8)",
    "SharedArrayBuffer.prototype": "new SharedArrayBuffer(8)",
    "DataView.prototype": "new DataView(new ArrayBuffer(8))",
    "Promise.prototype": "Promise.resolve(1)",
    "Iterator.prototype": "[1, 2, 3].values()",
    "DisposableStack.prototype": "new DisposableStack()",
    "AsyncDisposableStack.prototype": "new AsyncDisposableStack()",
}
for _e in ("Error", "EvalError", "RangeError", "ReferenceError", "SyntaxError",
           "TypeError", "URIError"):
    RECEIVERS[f"{_e}.prototype"] = f'new {_e}("e")'
RECEIVERS["AggregateError.prototype"] = 'new AggregateError([], "e")'
RECEIVERS["SuppressedError.prototype"] = 'new SuppressedError(1, 2, "e")'

_WIDTHS = ("Int8", "Uint8", "Uint8Clamped", "Int16", "Uint16", "Int32", "Uint32",
           "Float16", "Float32", "Float64", "BigInt64", "BigUint64")
for _w in _WIDTHS:
    RECEIVERS[f"{_w}Array.prototype"] = f"new {_w}Array(4)"

# Temporal's instances are made by a static rather than by `new`, and each
# needs different arguments, so they are named rather than derived.
RECEIVERS.update({
    "Temporal.Instant.prototype": "Temporal.Instant.fromEpochMilliseconds(0)",
    "Temporal.Duration.prototype": "Temporal.Duration.from({ hours: 1 })",
    "Temporal.PlainDate.prototype": "new Temporal.PlainDate(2026, 1, 1)",
    "Temporal.PlainTime.prototype": "new Temporal.PlainTime(1, 0, 0)",
    "Temporal.PlainDateTime.prototype": "new Temporal.PlainDateTime(2026, 1, 1)",
    "Temporal.PlainYearMonth.prototype": "new Temporal.PlainYearMonth(2026, 1)",
    "Temporal.PlainMonthDay.prototype": "new Temporal.PlainMonthDay(1, 1)",
    "Temporal.ZonedDateTime.prototype": '(new Temporal.PlainDateTime(2026, 1, 1)).toZonedDateTime("UTC")',
})

# `Intl`'s instances are all `new C(locales, options)`, and every one of them
# formats something different, so the receiver is named per surface.
RECEIVERS.update({
    "Intl.NumberFormat.prototype": 'new Intl.NumberFormat("en")',
    "Intl.DateTimeFormat.prototype": 'new Intl.DateTimeFormat("en")',
    "Intl.Collator.prototype": 'new Intl.Collator("en")',
    "Intl.PluralRules.prototype": 'new Intl.PluralRules("en")',
    "Intl.ListFormat.prototype": 'new Intl.ListFormat("en")',
    "Intl.RelativeTimeFormat.prototype": 'new Intl.RelativeTimeFormat("en")',
    "Intl.DisplayNames.prototype": 'new Intl.DisplayNames("en", { type: "region" })',
    "Intl.Segmenter.prototype": 'new Intl.Segmenter("en")',
    "Intl.Locale.prototype": 'new Intl.Locale("en")',
    "Intl.DurationFormat.prototype": 'new Intl.DurationFormat("en")',
})

# Plausible arguments, by surface. Round one tries prefixes of these.
ARGS = {
    "": ['"1"'],
    "Object": ["({ a: 1 })", '"a"', "({ b: 2 })"],
    "Object.prototype": ['"a"'],
    "Array": ["[1, 2, 3]"],
    "Array.prototype": ["1", "2", "3"],
    "String": ['"abc"', '"def"'],
    "String.prototype": ['"b"', "1", "2"],
    "Number": ["1", "2"],
    "Number.prototype": ["2"],
    "Math": ["1", "2", "3"],
    "JSON": ['"1"', "null", "2"],
    "Map.prototype": ['"k"', "1"],
    "Set.prototype": ["1", "2"],
    "WeakMap.prototype": ["({ a: 1 })", "1"],
    "WeakSet.prototype": ["({ a: 1 })"],
    "Promise": ["[Promise.resolve(1)]"],
    "Promise.prototype": ["(v: number) => v"],
    "Date": ['"2026-01-01"'],
    "Date.prototype": ["1", "2", "3"],
    "Reflect": ["({ a: 1 })", '"a"', "1"],
    "Atomics": ["new Int32Array(4)", "0", "1"],
    "Iterator": ["[1, 2].values()", "[3, 4].values()"],
    "Iterator.prototype": ["1", "2"],
    "DataView.prototype": ["0", "1"],
    "ArrayBuffer.prototype": ["0", "4"],
    "Error": ['new Error("e")', '"e"'],
    "Symbol": ['"s"'],
    "Function.prototype": ["({ a: 1 })", "[1, 2]"],
    # Temporal. Every one of these takes a value of its own type or an object
    # naming its fields, so the palette is that value: the second round can
    # rewrite from an `expected` message but the first has to get far enough
    # to produce one.
    "Temporal.Duration": ["({ hours: 1 })", "({ minutes: 30 })"],
    "Temporal.Duration.prototype": ["({ hours: 1 })", '"hours"'],
    "Temporal.Instant": ["0", "1"],
    "Temporal.Instant.prototype":
        ["Temporal.Instant.fromEpochMilliseconds(1)", "({ hours: 1 })"],
    "Temporal.PlainDate": ['"2026-01-01"', '"2026-06-01"'],
    "Temporal.PlainDate.prototype":
        ["new Temporal.PlainDate(2026, 6, 1)", "({ day: 2 })"],
    "Temporal.PlainTime": ['"01:00"', '"02:00"'],
    "Temporal.PlainTime.prototype":
        ["new Temporal.PlainTime(2, 0, 0)", "({ hour: 3 })"],
    "Temporal.PlainDateTime": ['"2026-01-01T00:00"', '"2026-06-01T00:00"'],
    "Temporal.PlainDateTime.prototype":
        ["new Temporal.PlainDateTime(2026, 6, 1)", "({ day: 2 })"],
    "Temporal.PlainYearMonth": ['"2026-01"', '"2026-06"'],
    "Temporal.PlainYearMonth.prototype":
        ["new Temporal.PlainYearMonth(2026, 6)", "({ day: 1 })"],
    "Temporal.PlainMonthDay": ['"01-01"', '"06-01"'],
    "Temporal.PlainMonthDay.prototype":
        ["new Temporal.PlainMonthDay(6, 1)", "({ year: 2026 })"],
    # `Intl`. A locale tag is what every static takes and a value of the kind
    # the formatter formats is what every instance method takes.
    "Intl": ['"en"', '"de"'],
    "Intl.NumberFormat": ['"en"', '"de"'],
    "Intl.NumberFormat.prototype": ["1234.5", "2000"],
    "Intl.DateTimeFormat": ['"en"', '"de"'],
    "Intl.DateTimeFormat.prototype": ["0", "1000"],
    "Intl.Collator": ['"en"', '"de"'],
    "Intl.Collator.prototype": ['"a"', '"b"'],
    "Intl.PluralRules": ['"en"', '"de"'],
    "Intl.PluralRules.prototype": ["1", "2"],
    "Intl.ListFormat": ['"en"', '"de"'],
    "Intl.ListFormat.prototype": ['["a", "b"]'],
    "Intl.RelativeTimeFormat": ['"en"', '"de"'],
    "Intl.RelativeTimeFormat.prototype": ["1", '"day"'],
    "Intl.DisplayNames": ['"en"', '({ type: "region" })'],
    "Intl.DisplayNames.prototype": ['"US"'],
    "Intl.Segmenter": ['"en"', '"de"'],
    "Intl.Segmenter.prototype": ['"a b"'],
    "Intl.Locale": ['"en"', '"de"'],
    "Intl.DurationFormat": ['"en"', '"de"'],
    "Intl.DurationFormat.prototype": ["({ hours: 1 })"],
    "DisposableStack.prototype": ["({ [Symbol.dispose]() {} })"],
    "AsyncDisposableStack.prototype":
        ["({ async [Symbol.asyncDispose]() {} })"],
}
for _w in _WIDTHS:
    ARGS[f"{_w}Array"] = ["[1, 2, 3]", "1"]
    ARGS[f"{_w}Array.prototype"] = ["0", "1", "2"]
ARGS["Uint8Array"] = ['"AAAA"']
ARGS["Uint8Array.prototype"] = ['"AAAA"', "0", "1"]

DEFAULT_ARGS = ["1", "2", "3"]

# The members whose argument no palette can guess and no error message names.
#
# The loop below rewrites a probe from the compiler's own `expected` message,
# which works wherever the refusal is about a type. It cannot work where the
# refusal is about a shape: `Iterator.zip` reads its sources off the argument
# as it is written, so what it says is that it needs them rather than what one
# would be, and the palette's `[1, 2].values()` is what `concat` wants rather
# than what this does. Left to the loop, two built members read as `unclear`,
# which is the same wrong answer the unannotated regexp probe used to give.
EXACT = {
    ("Iterator", "zip"): ['[[1, 2], ["a", "b"]]'],
    ("Iterator", "zipKeyed"): ['({ n: [1, 2], s: ["a", "b"] })'],
}

# Temporal's own, which are the same problem in bulk. A palette holds one
# expression per surface and half of these members take a value of the
# receiver's type while the other half take a duration, a fields object or a
# unit name. Neither is guessable from the other and the union in the message
# names no single type to rewrite from, so each is written out.
_DURATION = '({ hours: 1 })'
_ROUND = '({ smallestUnit: "seconds" })'
for _surface, _fields in [
    ("Temporal.Instant", '({ hours: 1 })'),
    ("Temporal.PlainDate", '({ day: 2 })'),
    ("Temporal.PlainTime", '({ hour: 2 })'),
    ("Temporal.PlainDateTime", '({ day: 2 })'),
    ("Temporal.PlainYearMonth", '({ month: 2 })'),
    ("Temporal.PlainMonthDay", '({ day: 2 })'),
    ("Temporal.Duration", '({ hours: 2 })'),
]:
    _proto = f"{_surface}.prototype"
    EXACT[(_proto, "add")] = [_DURATION]
    EXACT[(_proto, "subtract")] = [_DURATION]
    EXACT[(_proto, "with")] = [_fields]
    EXACT[(_proto, "round")] = [_ROUND]
    EXACT[(_proto, "withCalendar")] = ['"iso8601"']
EXACT[("Temporal.Duration.prototype", "total")] = ['"hours"']
EXACT[("Temporal.Instant", "from")] = ['"2026-01-01T00:00:00Z"']
EXACT[("Temporal.PlainYearMonth.prototype", "toPlainDate")] = ['({ day: 1 })']
EXACT[("Temporal.PlainMonthDay.prototype", "toPlainDate")] = ['({ year: 2026 })']
EXACT[("Temporal.PlainDateTime.prototype", "withPlainTime")] = ['({ hour: 2 })']

# An expression of each type the checker names in an `expected` message. What
# the second round of a probe is written from.
WITNESS = {
    "number": "1",
    "string": '"a"',
    "boolean": "true",
    "bigint": "1n",
    "void": "undefined",
    "unknown": "1",
    "object": "({ a: 1 })",
    "number[]": "[1, 2, 3]",
    "string[]": '["a", "b"]',
    "boolean[]": "[true]",
    "unknown[]": "[1, 2]",
    "Uint8Array": "new Uint8Array(4)",
    "ArrayBuffer": "new ArrayBuffer(8)",
    "Date": "new Date(0)",
    "RegExp": "/a/",
    # Temporal's types are `lib/global/temporal/` classes, so the checker names them
    # by their bare class name rather than by a path. Each is built by a static
    # or a constructor and none of them by a literal, so every one has to be
    # written down here.
    "Duration": "Temporal.Duration.from({ hours: 1 })",
    "Instant": "Temporal.Instant.fromEpochMilliseconds(0)",
    "PlainDate": "new Temporal.PlainDate(2026, 1, 1)",
    "PlainTime": "new Temporal.PlainTime(1, 0, 0)",
    "PlainDateTime": "new Temporal.PlainDateTime(2026, 1, 1)",
    "PlainYearMonth": "new Temporal.PlainYearMonth(2026, 1)",
    "PlainMonthDay": "new Temporal.PlainMonthDay(1, 1)",
}

_IDENT = re.compile(r"^[A-Za-z_$][A-Za-z0-9_$]*$")


def witness(ty):
    """An expression of the named type, or `None` where none is written down."""
    ty = ty.strip()
    if ty in WITNESS:
        return WITNESS[ty]
    if ty.endswith("[]"):
        inner = witness(ty[:-2])
        return f"[{inner}]" if inner else None
    m = re.match(r"^Promise<(.+)>$", ty)
    if m:
        inner = witness(m.group(1))
        return f"Promise.resolve({inner})" if inner else None
    m = re.match(r"^\((.*)\)\s*=>\s*(.+)$", ty)
    if m:
        ret = witness(m.group(2))
        params = m.group(1)
        return f"({params}) => {ret}" if ret else None
    return None


# A member name no surface will ever have, which is what asks a static surface
# whether it exists without naming anything it might really hold.
ABSENT_MEMBER = "__tsllvm_ledger_probe__"


def surface_probe(surface):
    """A program that asks whether this surface's type exists here at all.

    Two shapes, because the two kinds of surface answer different questions.

    A prototype surface is asked by building its receiver: if
    `new Temporal.PlainDate(2026, 1, 1)` does not compile, none of that
    prototype's forty members can be reached to ask about, and they share one
    reason rather than forty.

    A static surface cannot be asked by naming it. Reading `Math` or `JSON` on
    its own is a builtin used as a first-class value, which this compiler
    refuses on purpose, so that probe reports every live surface as absent.
    Calling a member the surface certainly does not have separates the two
    cleanly: a surface that exists answers about the member
    (`Math.__tsllvm_ledger_probe__` is not supported) and one that does not
    answers about itself (`Atomics` is not defined).
    """
    recv = RECEIVERS.get(surface)
    if recv is not None:
        return f"const v = {recv};\nconsole.log(typeof v);\n"
    if surface == "" or surface.endswith(".prototype"):
        return None
    return f"const v = {surface}.{ABSENT_MEMBER}();\nconsole.log(typeof v);\n"


def target_of(surface, name):
    """How a program spells this member, or `None` where a probe cannot."""
    if not _IDENT.match(name):
        return None
    if surface == "":
        return name
    if surface.endswith(".prototype"):
        recv = RECEIVERS.get(surface)
        return f"({recv}).{name}" if recv else None
    return f"{surface}.{name}"


def call_sources(target, arglists):
    """A call as a statement, not as an initialiser.

    `const v = Atomics.pause()` cannot be declared, `pause` answering `void`,
    so a member that returns nothing read as one this script could not call.
    An expression statement is valid whatever the member answers, so there is
    one shape here rather than one per return type.
    """
    for args in arglists:
        yield f"{target}({', '.join(args)});\nconsole.log(\"probed\");\n"


def first_round(surface, name, kind):
    """The candidate argument lists to try before reading any error."""
    if kind != "value":
        exact = EXACT.get((surface, name))
        if exact is not None:
            return [exact]
    palette = ARGS.get(surface, DEFAULT_ARGS)
    if kind == "value":
        return []
    return [palette[:n] for n in range(0, min(len(palette), 3) + 1)]


def read_source(target):
    return f"const v = {target};\nconsole.log(typeof v);\n"


# Two spellings, because a member of a `lib/` class is checked as a program
# function rather than as a table row: the table says `takes 1..2 argument(s)`
# and a class method says `expects at least 1 argument(s), got 0`. Reading only
# the first left every built Temporal method answering `unclear`.
_ARITY = re.compile(
    r"takes (\d+)(?:\.\.(\d+))? argument|expects at least (\d+) argument"
)
_EXPECTED = re.compile(r"expected `([^`]+)`, found")
# Every way the compiler says it wanted a function where it got something
# else. `Promise.try` says "takes a function", the iterator helpers say "needs
# a callback", and a member that says neither is one this cannot rewrite.
_NEEDS_CB = re.compile(r"needs a callback|takes a callback|takes a function|needs a function")


def next_round(surface, error, tried):
    """Argument lists worth trying, given what the compiler said about the last.

    Three things it says are worth acting on: how many arguments it wanted,
    what type it wanted for one of them, and that it wanted a callback. Each
    turns into a small number of further candidates rather than a search.
    """
    palette = ARGS.get(surface, DEFAULT_ARGS)
    out = []

    m = _ARITY.search(error)
    if m:
        want = int(m.group(2) or m.group(1) or m.group(3))
        pool = (palette * 4)[:want] if palette else ["1"] * want
        out.append(list(pool[:want]))

    m = _EXPECTED.search(error)
    if m:
        w = witness(m.group(1))
        if w:
            for base in tried:
                for i in range(len(base)):
                    cand = list(base)
                    cand[i] = w
                    out.append(cand)
                out.append(list(base) + [w])
            if not tried:
                out.append([w])

    if _NEEDS_CB.search(error):
        # A nullary callback as well as a unary one: `Promise.try(f)` calls `f`
        # with nothing, and a callback declared to take an argument it is never
        # given is a different error from the one being answered here.
        for cb in ("() => 1", "(x: number) => x"):
            for base in tried:
                out.append(list(base) + [cb])
            out.append([cb])

    seen, uniq = set(), []
    for c in out:
        k = tuple(c)
        if k in seen or list(c) in [list(t) for t in tried]:
            continue
        seen.add(k)
        uniq.append(c)
    return uniq[:8]
