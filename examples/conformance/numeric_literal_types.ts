// bun-diverges: bun's own inspector quotes a string with `"` where node uses
// `'` and breaks an object across lines at a width node keeps on one, which
// `examples/conformance/inspect.ts` already records. Every number here is the
// same number. node is the contract.
// Numeric literal types, and the sets of them a union makes.
//
// `100 | 101 | 102` is held exactly as a `number` is: the same eight bytes, the
// same representation choice, the same arithmetic. What the set buys is which
// values a program may write, which is what makes `tsc` reject `999` there and
// is what this compiler used to answer `number` for and accept.
//
// A boolean literal type is `boolean`, `true` and `false` being the whole of
// that type. A fractional literal type is refused where it is written, because
// membership is an equality between doubles and two spellings of the same
// fraction are not always the same one.
type Info = 100 | 101 | 102;
type Ok = 200 | 201 | 204;
type Status = Info | Ok;
type Sign = -1 | 0 | 1;

const info: Info = 101;
const ok: Status = 204;
const sign: Sign = -1;
console.log(info, ok, sign, typeof info);

// Arithmetic, comparison and conversion, all of which a `number` has and a set
// of them has too.
console.log(info + ok, info * 2, info < ok, String(ok), ok.toFixed(1));
const widened: number = info;
console.log(widened / 2, Math.max(info, ok));

// A wider set holds a narrower one, and nothing goes the other way: widening
// `number` back would accept every number where six values were meant.
type Any = Status | 500;
const any: Any = ok;
console.log(any);

// Narrowing. A comparison against a member is a comparison, so a `switch` over
// the set works the way one over string literals does.
function label(s: Status): string {
  switch (s) {
    case 100:
      return "continue";
    case 200:
      return "ok";
    case 204:
      return "empty";
    default:
      return "other " + String(s);
  }
}
console.log(label(100), label(200), label(204), label(102));

function positive(s: Sign): boolean {
  if (s === 1) {
    return true;
  }
  return false;
}
console.log(positive(1), positive(-1), positive(0));

// The four shapes a number reaches the runtime through: an array, a record, a
// map and an object layout, each of them written out and read back.
const list: Status[] = [100, 200, 204];
let total = 0;
for (const s of list) {
  total += s;
}
console.log(list, total, list.indexOf(200), list.includes(204));

const seen: Record<string, Status> = { home: 200, gone: 100 };
console.log(seen, Object.keys(seen).length);

const byCode = new Map<Status, string>();
byCode.set(200, "ok");
byCode.set(100, "continue");
console.log(byCode.get(200), byCode.get(204), byCode.size);

interface Row {
  code: Status;
  note: string;
}
const row: Row = { code: 201, note: "made" };
console.log(row, row.code, row.code + 1);

// And out through JSON, which is where a wrong representation would show.
console.log(JSON.stringify(list), JSON.stringify(seen), JSON.stringify(row));
export {};
