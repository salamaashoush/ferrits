"""Which proposal each member came from, and which edition shipped it.

From `finished-proposals.md`, whose last column is the expected publication
year, fetched 2026-09-03. Re-fetch before trusting it: the file moves as
proposals reach stage 4.

ES2027 is cumulative, so both years are kept countable here rather than merged.
"The ES2026 seven" is a claim someone will want to check, and this is what they
check it against.
"""

# proposal -> (edition year, the members it adds)
#
# `Temporal` is deliberately empty: it is 200-odd members and its list comes
# from the engine dump at run time, so there is one copy of it rather than two.
PROPOSALS = {
    "Upsert": (2026, [
        "Map.prototype.getOrInsert",
        "Map.prototype.getOrInsertComputed",
        "WeakMap.prototype.getOrInsert",
        "WeakMap.prototype.getOrInsertComputed",
    ]),
    "JSON.parse source text access": (2026, [
        "JSON.rawJSON",
        "JSON.isRawJSON",
    ]),
    "Iterator Sequencing": (2026, ["Iterator.concat"]),
    "Uint8Array to/from Base64": (2026, [
        "Uint8Array.fromBase64",
        "Uint8Array.fromHex",
        "Uint8Array.prototype.toBase64",
        "Uint8Array.prototype.toHex",
        "Uint8Array.prototype.setFromBase64",
        "Uint8Array.prototype.setFromHex",
    ]),
    "Math.sumPrecise": (2026, ["Math.sumPrecise"]),
    "Error.isError": (2026, ["Error.isError"]),
    "Array.fromAsync": (2026, ["Array.fromAsync"]),
    "Explicit Resource Management": (2027, [
        "Symbol.dispose",
        "Symbol.asyncDispose",
        "DisposableStack.prototype.use",
        "DisposableStack.prototype.adopt",
        "DisposableStack.prototype.defer",
        "DisposableStack.prototype.move",
        "DisposableStack.prototype.dispose",
        "AsyncDisposableStack.prototype.use",
        "AsyncDisposableStack.prototype.adopt",
        "AsyncDisposableStack.prototype.defer",
        "AsyncDisposableStack.prototype.move",
        "AsyncDisposableStack.prototype.disposeAsync",
    ]),
    "Atomics.pause": (2027, ["Atomics.pause"]),
    "Joint Iteration": (2027, ["Iterator.zip", "Iterator.zipKeyed"]),
    "Temporal": (2027, []),
}

# What no probe over the intrinsics can see.
#
# Two kinds. `using` and `await using` are syntax, so there is no member to
# enumerate; `SuppressedError`'s `error` and `suppressed` are own properties of
# the instance rather than of the prototype, so the engine dump walks straight
# past them. Both are asked for by writing the program that needs them.
SYNTAX = {
    "Explicit Resource Management": [
        ("using", "class R { [Symbol.dispose]() {} }\n"
                  "function f() { using r = new R(); void r; }\nf();\n"),
        ("await using", "class A { async [Symbol.asyncDispose]() {} }\n"
                        "async function f() { await using a = new A(); void a; }\nvoid f();\n"),
        ("new SuppressedError", 'const e = new SuppressedError(1, 2, "m");\n'
                                "console.log(e.error, e.suppressed);\n"),
    ],
}


def temporal_members(members):
    """Temporal's surface, from whichever engine had it."""
    return sorted(
        (f"{s}.{n}" if s else n)
        for (s, n) in members
        if s == "Temporal" or s.startswith("Temporal.")
    )
