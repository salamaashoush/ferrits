// A class made in a function keeps its statics on the constructor that
// evaluation made, so they are let go with it: a string, an array and the
// instances a static made, each turn. Read by name, through `this`, through
// a class over the factory's, and through an interface the class is handed
// to.
const turns = Number(process.argv[2] ?? "500");

interface Labelled {
  readonly label: string;
  names: string[];
  describe(): string;
}

function make(label: string) {
  return class {
    static label = label;
    static names: string[] = [];
    static made: object[] = [];
    static {
      this.names.push("first-" + label);
    }
    static add(name: string): number {
      this.names.push(label + ":" + name);
      return this.names.length;
    }
    static describe(): string {
      return this.label + "/" + this.names.join(",");
    }
    static create(): object {
      const one = new this();
      this.made.push(one);
      return one;
    }
    text = label + "!";
  };
}

function read(l: Labelled): number {
  l.names.push("through");
  return l.describe().length + l.label.length;
}

let total = 0;
for (let i = 0; i < turns; i++) {
  const C = make("item-" + i);
  total += C.add("a") + C.add("b");
  C.create();
  C.create();
  total += C.made.length + C.describe().length;
  class Over extends C {
    static extra = "extra-" + i;
    static both(): string {
      return this.extra + this.label;
    }
  }
  total += Over.both().length + Over.add("c") + Over.names.length;
  total += read(C) + read(Over);
}
console.log(total);
