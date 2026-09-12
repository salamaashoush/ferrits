# ECMAScript compatibility work

The acceptance scope is cumulative ECMA-262 through ES2027. ES2026 is the
published 17th edition, June 2026; ES2027 requirements are tracked against the
draft at `b7865f0eed2021720f84d561289401bc414874d0` until publication.
The pinned draft contains explicit resource management, joint iteration and
Atomics.pause. Temporal remains in implementation scope through its stage-4
proposal, whose full text is not merged into this draft. Its source is
`tc39/proposal-temporal` at `e8cc03fc970a65a3359e8870e3b35e687ac94e55`;
the proposal registry assigns it an expected 2027 publication year.
The ES2026 introduction includes JSON reviver source access;
counting newly added property names cannot establish implementation of that
algorithm or of the language inherited from earlier editions.

The source used here is the `es2026` tag of `tc39/ecma262`, commit
`0248456c758431e4bb8e5d26333ff1865123c9cd`. Test262 is pinned at
`72faf8ec1445c55149615e8b35187830783aba1a`, and `tc39/proposals` at
`c4d5e6e8147dd8a4593d99cebf123fe9f79e0e0d`. Expected publication years
in the proposals repository do not override the published specification.
[Ecma's publication page](https://ecma-international.org/publications-and-standards/standards/ecma-262/)
identifies the normative HTML and edition.

## Property enumeration

`OrdinaryOwnPropertyKeys` orders array indices numerically, other strings by
property creation, and Symbols by property creation. An array index ends at
4294967294. The string 4294967295, leading-zero strings, and negative zero
belong to the second group.

Fixed layouts already carry a compiler-computed enumeration order. Correcting
its index predicate adds no runtime work. Runtime records use the existing map
storage, but their enumeration must not inherit Map's insertion-only order.
Record enumeration obtains an optional permutation of entry positions,
shared by keys, values, entries, inspection and JSON. Ordered records need no
permutation allocation. Sorting positions preserves the map's entries, borrowed
slots and insertion history; it does not change Map iteration. Ordinary typed
field reads, stores and method dispatch retain their existing paths.

An ordered record caches its checked slot count in the padding word already
holding its null-prototype bit. The slot count grows on append, so inserting a
key needs no new invalidation operation. Compaction, clear and internal key
replacement invalidate before a previous count can recur. Relaxed atomic
access permits concurrent enumeration of an otherwise immutable shared record.
There is no additional word in a Map or record. Records too large for the
cached count still take the full ordering check.

This addresses string-key ordering in records. Runtime creation order for
optional fixed-layout fields and Symbol-key enumeration require further work.
The permutation is not a property-descriptor or Proxy implementation.

## Remaining architectural requirements

A completion's kind is independent of its value. In particular,
`throw undefined` is an abrupt completion. Disposal lowering must route a
successful disposal back to the incoming completion and route a throwing
disposal to a throw, without testing the saved exception against undefined.
The existing separate normal and unwind blocks can carry this distinction;
no tagged completion allocation is needed. Suppression combines two throws
even when either value is undefined. The distinct SuppressedError class and
its two observable fields remain separate work.

Disposal during a return, break or continue also leaves its own handler scope.
That cleanup records the enclosing unwind depth, as a finally block already
does. A failure then reaches the outer handler instead of reentering the same
resource's disposal pad and disposing it twice.

Dynamic operations must reuse typed values and their ownership. Proxy traps
require shared internal property operations, descriptor invariants, receiver
propagation and abrupt completion. They cannot be implemented by replacing
every static field access with unconditional dynamic dispatch. Escaping aliases
and callbacks must agree on the identity and mutations of the same object.

JSON revivers need this holder/property behavior, postorder traversal, deletion,
and parse-node source records checked against the current property value.
Calling a callback on immutable parser output would miss mutations to later
properties. Generator completion needs distinct yield, return and resume types
through inference, MIR splitting and runtime ownership. Weak references need
job-lifetime retention and collector integration; strong Map keys cannot supply
that behavior. Runtime eval also needs lexical environments and runtime code
execution; compile-time folding of literal strings does not implement eval.

These requirements reopen historical exclusions. They remain incomplete until
executable coverage establishes their behavior on native and browser targets.
