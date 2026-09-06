// A type guard reached through a namespace import. It is the same declaration
// a named import reaches and carries the same predicate, and this path knew
// only a method's, so `Option.isSome(o)` narrowed nothing and every read of
// `o.value` behind one was refused. A library exporting one module per data
// structure writes every guard that way, which is what `Option`, `Exit` and
// `Cause` are.
import * as O from "./t_predicate_ns_lib.ts";
import { isSome, isSomeFn } from "./t_predicate_ns_lib.ts";

const o: O.Option = { _tag: "Some", value: 2 };

if (isSomeFn(o)) console.log(o.value);
if (isSome(o)) console.log(o.value);
if (O.isSomeFn(o)) console.log(o.value);
if (O.isSome(o)) console.log(o.value);
