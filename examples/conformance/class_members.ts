// Static fields and methods, `#private` fields, and rest parameters.

class Registry {
  static made: number = 0;
  static prefix: string = "r";

  #id: number;
  private label: string;

  constructor(label: string) {
    Registry.made = Registry.made + 1;
    this.#id = Registry.made;
    this.label = label;
  }

  static make(label: string): Registry {
    return new Registry(label);
  }

  static reset(): void {
    Registry.made = 0;
  }

  name(): string {
    return Registry.prefix + this.#id + ":" + this.label;
  }

  id(): number {
    return this.#id;
  }
}

const a = Registry.make("first");
const b = Registry.make("second");
console.log(Registry.made, a.name(), b.name());
console.log(a.id() + b.id());
for (const key in a) {
  console.log("field", key);
}
Registry.reset();
console.log(Registry.made);

class Timed extends Registry {
  at: number;
  constructor(label: string, at: number) {
    super(label);
    this.at = at;
  }
}
const t = new Timed("third", 99);
console.log(Registry.made, t.name(), t.at);

// A class expression takes its name from the binding, which is the only name
// a layout can be hung on.
const Slot = class {
  held: number;

  constructor(held: number) {
    this.held = held;
  }

  take(): number {
    const was = this.held;
    this.held = 0;
    return was;
  }
};

const slot = new Slot(12);
console.log(slot.take(), slot.take());

function total(start: number, ...rest: number[]): number {
  let sum = start;
  for (const n of rest) {
    sum = sum + n;
  }
  return sum;
}
console.log(total(1), total(1, 2), total(1, 2, 3, 4));

function tag(sep: string, ...words: string[]): string {
  return words.join(sep);
}
console.log("[" + tag("-") + "]", tag("-", "a"), tag("-", "a", "b", "c"));
