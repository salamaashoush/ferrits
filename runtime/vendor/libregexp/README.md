# libregexp

QuickJS-ng's regular expression engine and the Unicode tables it reads,
copied unmodified from https://github.com/quickjs-ng/quickjs at
`2f0aa72a6b09cf69ff06399bcf9f4c083ac1a278`: `libregexp.c`, `libregexp.h`, `libregexp-opcode.h`,
`libunicode.c`, `libunicode.h`, `libunicode-table.h` and `cutils.h`.
MIT, see `LICENSE`.

It is an ECMAScript backtracking engine, the one QuickJS runs Test262's
RegExp tests through. `runtime/regexp.c` matches a pattern with it where
the compiled matcher cannot: lookaround, backreferences, a count over a
group, and the `u` and `v` flags.
