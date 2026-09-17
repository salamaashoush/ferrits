// An enum holding numbers and strings, whose type is the union of the two,
// and members worth a constant expression: another member, another enum's, and
// arithmetic over them, the bitwise operators on thirty-two bits. The object an
// enum is in JavaScript is folded where a program asks for its keys, values or
// entries, with the reverse mapping's numeric keys first as `Object.keys`
// walks them.

enum Mixed { No = 0, Yes = "YES", Maybe = 2, Other }
console.log(Mixed.No, Mixed.Yes, Mixed.Maybe, Mixed.Other, Mixed[0], Mixed[2], Mixed[3]);
const pick = (m: Mixed): string => (m === Mixed.Yes ? "y" : m === Mixed.No ? "n" : String(m));
console.log(pick(Mixed.Yes), pick(Mixed.No), pick(Mixed.Other));
console.log(Object.keys(Mixed), Object.values(Mixed));
const all: Mixed[] = [Mixed.No, Mixed.Yes, Mixed.Maybe];
console.log(all, all.map((m) => typeof m), JSON.stringify(all));
function label(m: Mixed): string {
  switch (m) {
    case Mixed.No: return "no";
    case Mixed.Yes: return "yes";
    default: return "other " + m;
  }
}
console.log(all.map(label), label(Mixed.Other));
enum Flags { A = 1 << 0, B = 1 << 1, C = A | B, D = ~A & 7, E = (B * 4) ** 2 - 1, F = -A >>> 28, G = 7 % 4 }
console.log(Flags.A, Flags.B, Flags.C, Flags.D, Flags.E, Flags.F, Flags.G, Flags[3], Flags[6]);
enum Names { Base = "svc", Full = Base + ":" + `main`, Other = Flags.C, Next }
console.log(Names.Base, Names.Full, Names.Other, Names.Next);
