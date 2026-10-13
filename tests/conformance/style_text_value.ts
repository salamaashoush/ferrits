// `util.styleText` kept as a value and called later, and the stream it is told
// to ask.
//
// A command-line program finds `styleText` once and holds on to it, so what it
// calls is a function in a variable rather than the member of a module: the
// format arrives as whatever that function's first parameter is, and the
// options as an object built at the call. Three things there are node's rules
// and each is easy to lose on the way through a variable.
//
// The options name a stream, and it is that stream which decides whether the
// codes are written, together with `FORCE_COLOR`, `NO_COLOR` and
// `NODE_DISABLE_COLORS`, which node reads out of `process.env` at every call
// rather than once. A format that is not a style is refused in node's own
// words, as a `TypeError` under node's code, and it is refused even where no
// colour was going to be written. And text that already ends a style part of
// the way through has that style opened again after the ending, so a styled
// word inside a styled line does not switch the rest of the line off.
//
// The environment is set here rather than inherited, so no answer below
// depends on whose terminal this runs in: under `NO_COLOR` no stream takes
// colour, a terminal included, and under `FORCE_COLOR` every stream does, a
// pipe included. `FORCE_COLOR` is never set while `NO_COLOR` is, because node
// warns about the pair on standard error with its process id in the line.
//
// The names that are not styles are written `as never`, which is the only way
// past `@types/node`: its format is a union of the names node has. `none` goes
// past it the same way, being a format node takes and that union leaves out.
import * as util from "node:util";
import { styleText as imported } from "node:util";

type StyleText = typeof import("node:util").styleText;
type Style = Parameters<StyleText>[0];
type Output = "stdout" | "stderr";

function show(label: string, text: string): void {
  console.log(label, JSON.stringify(text));
}

function attempt(label: string, styled: () => string): void {
  try {
    show(label, styled());
  } catch (e) {
    const refusal = e as { code?: string; message?: string };
    console.log(label, e instanceof TypeError, refusal.code, refusal.message);
  }
}

delete process.env["FORCE_COLOR"];
delete process.env["NODE_DISABLE_COLORS"];
process.env["NO_COLOR"] = "1";

// Found on first use and kept, which is how a program that may run where
// there is no `node:util` holds it.
let styleText: StyleText | undefined | null = null;

function paint(style: Style, text: string, to: Output = "stderr"): string {
  if (styleText === null) {
    try {
      styleText = util.styleText;
    } catch {
      styleText = undefined;
    }
  }
  const stream = globalThis.process?.[to];
  return styleText && stream ? styleText(style, text, { stream }) : text;
}

// Asked of the stream, under `NO_COLOR`: nothing is written.
show("stderr", paint("bold", "heading"));
show("stdout", paint("yellow", "warning", "stdout"));
show("list", paint(["red", "bold"], "both", "stdout"));

// Not asked at all, which writes the codes whatever the stream is.
const held: StyleText = util.styleText;
const unasked = { validateStream: false };
show("one", held("red", "x", unasked));
show("several", held(["red", "bold", "underline"], "x", unasked));
show("reversed", held(["underline", "bold", "red"], "x", unasked));
show("none", held("none" as never, "x", unasked));
show("none among", held(["none" as never, "green", "none" as never], "x", unasked));
show("empty list", held([], "x", unasked));
show("hex", held("#f80", "x", unasked));
show("hex in full", held("#0000FF", "x", unasked));
show("empty text", held("italic", "", unasked));
show("stream and unasked", held("cyan", "x", { stream: process.stderr, validateStream: false }));
show("no options", held("cyan", "x"));
show("empty options", held("cyan", "x", {}));
show("undefined options", held("cyan", "x", undefined));

// A style ended inside the text is opened again after the ending, and one
// that ends the text is left alone. Bold and dim share an ending, so theirs
// stays where it is with the opening after it.
const word = held("blue", "word", unasked);
show("inside", held("red", `a ${word} b`, unasked));
show("at the end", held("red", `a ${word}`, unasked));
show("bold in bold", held("bold", `a ${held("bold", "b", unasked)} c`, unasked));
show("dim in bold", held("bold", `a ${held("dim", "b", unasked)} c`, unasked));
show("in a list", held(["bold", "red"], `a ${held("red", "b", unasked)} c`, unasked));
show("hex inside", held("#ff0000", `a ${word} b`, unasked));

// `FORCE_COLOR` decides for every stream, a pipe included, and node reads it
// at the call: `1`, `2`, `3`, `true` and the empty string are yes, and
// anything else is no.
delete process.env["NO_COLOR"];
for (const force of ["1", "0", "", "2", "false", "3", "true", "yes"]) {
  process.env["FORCE_COLOR"] = force;
  show(
    `FORCE_COLOR=${JSON.stringify(force)}`,
    [paint("red", "e"), paint("red", "o", "stdout"), held("red", "d")].join(" "),
  );
}

// What is not a style is refused, and before the stream's answer matters:
// `FORCE_COLOR` is still `yes` here, under which nothing is coloured.
attempt("unknown name", () => paint("teal" as never, "x"));
attempt("unknown in a list", () => paint(["red", "teal" as never], "x"));
attempt("not a hex colour", () => paint("#12", "x"));
attempt("a hex colour too long", () => held("#12345", "x", unasked));
attempt("empty name", () => held("" as never, "x", unasked));
attempt("a quote in it", () => held("it's" as never, "x", unasked));
attempt("a number", () => held(5 as never, "x", unasked));
attempt("a number in a list", () => held(["red", 5 as never], "x", unasked));
attempt("null", () => held(null as never, "x", unasked));
attempt("an object", () => held({ red: true } as never, "x", unasked));
attempt("a list in a list", () => held(["red", ["bold", "dim"] as never], "x", unasked));
attempt("too long to quote", () => held("z".repeat(200) as never, "x", unasked));

// Passed and stored, read off the module and imported by name: the same
// function however it was reached.
function through(style: (format: Style, text: string) => string): string {
  return style("magenta", "passed");
}
process.env["FORCE_COLOR"] = "1";
show("passed", through(util.styleText));
show("imported by name", through(imported));
const table: { name: string; style: StyleText }[] = [
  { name: "member", style: util.styleText },
  { name: "import", style: imported },
];
for (const row of table) show(row.name, row.style("green", "stored", { stream: process.stdout }));

// The same options where the member is called directly.
show("direct, a variable", imported("red", "x", unasked));
show("direct, a stream", imported("red", "x", { stream: process.stderr }));
process.env["FORCE_COLOR"] = "0";
show("direct, unforced", imported("red", "x", { stream: process.stderr }));
attempt("direct, unknown name", () => imported("teal" as never, "x"));
