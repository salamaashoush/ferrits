// A body above the declaration it reads. A function and a method both run
// later than the module's own statements, so a name declared below is a name
// they may use, and `declare_consts` is what binds it before the file is
// walked. Without that the reference fell through to the `number` an unknown
// symbol answers, and a `Float32Array` was reported as "cannot index into
// `number`": a message about the recovery type rather than about the program.
function scaled(v: number): number { return floats[0]! * v; }

class Reader {
  read(): string { return `${label}:${counts[1]!}:${enabled}`; }
}

const floats = new Float32Array(4);
const label = "row";
const enabled = true;
const counts = [10, 20, 30];

floats[0] = 2;
console.log(scaled(3), new Reader().read());

// A class of the program's own is bound by its name the same way, and one
// declared below the body that names it is the ordinary shape of a pair.
function describe(): string { return holder.tag; }
class Tag { tag = "t"; }
const holder = new Tag();
console.log(describe());
