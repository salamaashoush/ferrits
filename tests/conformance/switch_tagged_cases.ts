// A `switch` over a value that is one of several kinds. The value is a cell,
// and a `case` is compared with it the way `===` compares: by what the two
// hold. Compared as cells, a number never matched, two cells holding one
// number being two cells, while a string, a boolean and `null` did.

function label(v: number | string): string {
  switch (v) {
    case 0: return "zero";
    case 1.5: return "frac";
    case "YES": return "yes";
    case 7: return "seven";
    default: return "other " + v;
  }
}
console.log([0, 1.5, "YES", 7, 8, "no"].map(label));
function pick(v: number | string | boolean | null): string {
  switch (v) {
    case 0: return "zero";
    case true: return "t";
    case null: return "null";
    case "a": return "a";
    default: return "other";
  }
}
console.log([0, true, null, "a", false, 1].map(pick));
