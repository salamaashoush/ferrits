// A literal under `as const` is that literal: `flag ? ("all" as const) : names`
// is the literal or the list, which a parameter wanting `"all" | string[]`
// takes as `tsc` does.
function take(x: string[] | "all" | undefined): string {
  return x === "all" ? "every" : x ? x.join("+") : "none";
}
function pick(flag: boolean, names: string[] | undefined) {
  const which = flag ? ("all" as const) : names;
  return take(which);
}
console.log(pick(true, undefined), pick(false, ["a", "b"]), pick(false, undefined));
const code = Math.random() > 2 ? (7 as const) : "seven";
const seen: 7 | string = code;
console.log(seen, typeof seen);
const mode = "fast" as const;
const modes: ("fast" | "slow")[] = [mode, "slow"];
console.log(modes);
// A left that is only ever falsy is never what `||` answers.
const empty: "" = "";
console.log(empty || 5);
