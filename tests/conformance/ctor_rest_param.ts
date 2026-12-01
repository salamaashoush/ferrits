class Bag {
  items: number[];
  constructor(...items: number[]) {
    this.items = items;
  }
}

class Tagged {
  head: string;
  sep: string;
  tail: string[];
  constructor(head: string, sep: string = "-", ...tail: string[]) {
    this.head = head;
    this.sep = sep;
    this.tail = tail;
  }
  format(): string {
    return this.head + ":" + this.tail.join(this.sep);
  }
}

class SubTagged extends Tagged {
  extra: number;
  constructor(extra: number, ...rest: string[]) {
    super("sub", "/", ...rest);
    this.extra = extra;
  }
}

class ImplicitSub extends Bag {
  tag = "implicit";
}

class Box<T> {
  values: T[];
  constructor(...values: T[]) {
    this.values = values;
  }
}

console.log(new Bag().items.join(","));
console.log(new Bag(1, 2, 3).items.join(","));
const nums = [10, 20, 30];
console.log(new Bag(...nums).items.join(","));
console.log(new Bag(0, ...nums, 40).items.join(","));

console.log(new Tagged("a").format());
console.log(new Tagged("a", "|").format());
console.log(new Tagged("a", "|", "x", "y", "z").format());

const st = new SubTagged(7, "p", "q");
console.log(st.extra, st.format());

const imp = new ImplicitSub(4, 5, 6);
console.log(imp.tag, imp.items.join(","));

const BagCtor = Bag;
console.log(new BagCtor(8, 9).items.join(","));
console.log(Bag.length, Tagged.length, SubTagged.length, ImplicitSub.length);

const bs = new Box("hello", "world");
console.log(bs.values.join(" "));
const bn = new Box<number>(1.5, 2.5);
console.log(bn.values.join("+"));
