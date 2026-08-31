// `util.styleText`, which is how a command-line program colours what it
// prints.
//
// Four things about it are node's rules rather than shorthands, and each is a
// place an implementation drifts. The format may be a list, and then the codes
// go on in the order they were written and come off in the reverse, so
// `["red", "bold"]` is red outside bold. It may be a hex colour, which has no
// entry in the table and turns off with the code every foreground uses. The
// codes are written only where the destination is a terminal, which is what
// `validateStream` decides and why every call here says so: without it this
// file would print one thing into a pipe and another into a terminal. And the
// aliases are the same codes under a second spelling, so a program that writes
// `grey` and one that writes `gray` have to come out the same.
//
// Every name here is written as a literal because node's own types accept only
// those: `for (const n of names) styleText(n, ...)` is a type error there, and
// a file this gate reads has to be one `tsc --strict` accepts. The same rule
// keeps the aliases out of this file. `grey`, `blackBright`, `faint`,
// `conceal`, `crossedOut`, `doubleUnderline`, `bgGrey`, `framed` and
// `overlined` are all in node's own table and all in this runtime's, and none
// of them is in `@types/node`'s `InspectColor`; a hex colour inside a list is
// the same, accepted where it runs and refused where it is checked.
import { styleText } from "node:util";

console.log(JSON.stringify(styleText("reset", "x", { validateStream: false })));
console.log(JSON.stringify(styleText("bold", "x", { validateStream: false })));
console.log(JSON.stringify(styleText("dim", "x", { validateStream: false })));
console.log(JSON.stringify(styleText("italic", "x", { validateStream: false })));
console.log(
  JSON.stringify(styleText("underline", "x", { validateStream: false })),
);
console.log(JSON.stringify(styleText("inverse", "x", { validateStream: false })));
console.log(JSON.stringify(styleText("red", "x", { validateStream: false })));
console.log(JSON.stringify(styleText("green", "x", { validateStream: false })));
console.log(JSON.stringify(styleText("blue", "x", { validateStream: false })));

console.log(JSON.stringify(styleText("gray", "x", { validateStream: false })));
console.log(JSON.stringify(styleText("bgRed", "x", { validateStream: false })));
console.log(
  JSON.stringify(styleText("bgWhiteBright", "x", { validateStream: false })),
);
console.log(
  JSON.stringify(styleText("strikethrough", "x", { validateStream: false })),
);
console.log(JSON.stringify(styleText("hidden", "x", { validateStream: false })));
console.log(JSON.stringify(styleText("blink", "x", { validateStream: false })));

// A list, and the same list the other way round: the order is observable.
console.log(
  JSON.stringify(styleText(["red", "bold"], "layered", { validateStream: false })),
);
console.log(
  JSON.stringify(styleText(["bold", "red"], "layered", { validateStream: false })),
);
console.log(
  JSON.stringify(
    styleText(["red", "bold", "underline"], "three", { validateStream: false }),
  ),
);
console.log(JSON.stringify(styleText([], "none", { validateStream: false })));

// A hex colour, in both lengths and both cases. The short form doubles each
// digit, so `#f80` is `#ff8800` rather than `#0f0800`.
console.log(JSON.stringify(styleText("#f80", "hex", { validateStream: false })));
console.log(
  JSON.stringify(styleText("#FF8800", "hex", { validateStream: false })),
);
console.log(
  JSON.stringify(styleText("#0000ff", "hex", { validateStream: false })),
);

// The default is to write nothing into a pipe, which is what this is.
console.log(JSON.stringify(styleText("red", "plain")));
console.log(JSON.stringify(styleText(["red", "bold"], "plain")));

// Empty text keeps the codes around it, which is what makes a styled cell of a
// table line up with an unstyled one.
console.log(JSON.stringify(styleText("bold", "", { validateStream: false })));
