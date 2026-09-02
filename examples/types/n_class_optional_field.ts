class Box {
  label?: string;
  count?: number;
  readonly tag?: string;
  static shared?: number;

  constructor(o?: { label?: string; tag?: string }) {
    this.label = o?.label;
    this.tag = o?.tag;
  }
}

class Crate extends Box {
  extra?: number;
}

const empty = new Box();
console.log(empty.label ?? "no label", empty.count ?? -1, empty.tag ?? "no tag");
console.log(empty.count === undefined, Box.shared ?? -2);

const full = new Box({ label: "L", tag: "T" });
full.count = 7;
console.log(full.label ?? "no label", full.count ?? -1, full.tag ?? "no tag");

const derived = new Crate();
console.log(derived.count ?? -3, derived.extra ?? -4, derived.extra === undefined);
