// A class handed where an interface is wanted is read through it by its
// statics: a field, an accessor and a method each answer the member of
// that name, a method running with the class as `this`, and a store
// through the interface lands in the class's static or its setter. A class
// below another is read as itself.
export {};

interface Described {
  readonly label: string;
  size: number;
  describe(): string;
  scaled(by: number): number;
}

class Small {
  static label = "small";
  static size = 1;
  static describe(): string {
    return this.label + ":" + this.size;
  }
  static scaled(by: number): number {
    return this.size * by;
  }
}

class Large {
  static label = "large";
  static stored = 100;
  static get size(): number {
    return this.stored;
  }
  static set size(v: number) {
    this.stored = v;
  }
  static describe(): string {
    return this.label + "!" + this.size;
  }
  static scaled(by: number): number {
    return this.stored / by;
  }
}

class Huge extends Large {
  static label = "huge";
  static stored = 1000;
  static describe(): string {
    return "HUGE " + this.label;
  }
}

function show(d: Described): string {
  return d.label + " " + d.size + " " + d.describe() + " " + d.scaled(4);
}
console.log(show(Small));
console.log(show(Large));
console.log(show(Huge));

const all: Described[] = [Small, Large, Huge];
for (const d of all) {
  console.log(d.describe(), d.label.length);
}

function grow(d: Described): number {
  d.size = d.size + 1;
  return d.size;
}
console.log(grow(Small), Small.size);
console.log(grow(Large), Large.stored);
console.log(grow(Huge), Huge.stored, Large.stored);

interface Maker {
  make(): { id: number };
  readonly made: number;
}
class Widget {
  static made = 0;
  id: number;
  constructor() {
    Widget.made += 1;
    this.id = Widget.made;
  }
  static make(): Widget {
    return new this();
  }
}
function build(m: Maker): number {
  return m.make().id + m.make().id + m.made;
}
console.log(build(Widget));

const picked: Described = all.length > 2 ? Small : Large;
console.log(picked.describe());

// A list of classes under a `const` parameter bounded by the interface is
// the tuple of them, each still the class it is, and reads as the bound
// where a function takes it that way.
interface Labelled {
  readonly label: string;
}
interface Group<Members extends ReadonlyArray<Labelled>> {
  readonly members: Members;
  readonly size: number;
}
function group<const Members extends ReadonlyArray<Labelled>>(members: Members): Group<Members> {
  return { members, size: members.length };
}
function labels(xs: ReadonlyArray<Labelled>): string {
  return xs.map((x) => x.label).join(",");
}
const pair: Group<[typeof Small, typeof Huge]> = group([Small, Huge]);
console.log(pair.size, pair.members[0].size, pair.members[1].stored, labels(pair.members));
