// A parameter the body reassigns from its own fields, `if (fresh) t =
// t.regular`, may borrow from what the caller passed rather than count each
// link. What could end such a borrow is a call that replaces the field: one
// below does exactly that while the walk is still using the value, and the
// value it read has to survive it. A factory that fills in the object it just
// made, and a store of the walked value into one, are the other two shapes.
class Lit {
  regular: Lit;
  fresh: Lit | null = null;
  label: string;
  constructor(label: string, regular?: Lit) {
    this.label = label;
    this.regular = regular ?? this;
  }
}

function make(label: string, regular: Lit): Lit {
  const l = new Lit(label);
  l.regular = regular;
  return l;
}

function freshOf(t: Lit): Lit {
  if (t.fresh === null) {
    const f = make(t.label + "'", t);
    f.fresh = f;
    t.fresh = f;
  }
  return t.fresh;
}

function related(a: Lit, b: Lit): boolean {
  if (a.fresh === a) a = a.regular;
  if (b.fresh === b) b = b.regular;
  freshOf(a);
  return a === b || a.label === b.label;
}

function replaceRegular(t: Lit): void {
  t.regular = new Lit("replaced");
}

function walkAndReplace(t: Lit): string {
  if (t.fresh === t) t = t.regular;
  const before = t.label;
  replaceRegular(t);
  return before + ">" + t.label + ">" + t.regular.label;
}

const one = new Lit("one");
const two = new Lit("two");
let n = 0;
for (let i = 0; i < 1000; i++) {
  if (related(freshOf(one), one)) n++;
  if (related(one, freshOf(two))) n += 10;
}
console.log(n, freshOf(one).label, freshOf(two).regular.label);
console.log(walkAndReplace(freshOf(new Lit("x"))));
