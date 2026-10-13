// A class whose base is a call inherits the statics of the class that call
// made: read by name, through a class below it, or through a value, each
// finds the static of that evaluation of the factory and runs it with the
// class that was named as `this`. Two classes over two calls of one factory
// share nothing.
export {};

function base(tag: string) {
  let created = 0;
  return class {
    static tag = tag;
    static registry: string[] = [];
    static who(): string {
      return this.tag + "/" + this.name;
    }
    static create() {
      created += 1;
      return new this();
    }
    static get created(): number {
      return created;
    }
    static register(name: string): number {
      this.registry.push(tag + ":" + name);
      return this.registry.length;
    }
    hello(): string {
      return "hello " + tag;
    }
  };
}

class One extends base("one") {}
class Two extends base("two") {
  static tag = "TWO";
  static extra = 2;
  static who(): string {
    return "two is " + this.tag + " plus " + this.extra;
  }
}
class Deep extends One {
  static depth = 2;
  static describe(): string {
    return this.who() + " at " + this.depth;
  }
}

console.log(One.tag, Two.tag, Deep.tag);
console.log(One.who(), "|", Two.who(), "|", Deep.who());
console.log(One.create().hello(), Two.create().hello(), Deep.create().hello());
console.log(One.create() instanceof One, Two.create() instanceof Two, Deep.create() instanceof One);
console.log(One.created, Two.created, Deep.created);
console.log(One.register("a"), Deep.register("b"), Two.register("c"));
console.log(One.registry.join(","), "|", Two.registry.join(","), "|", Deep.registry.join(","));
console.log(Deep.describe());

function tagOf(c: typeof One): string {
  return c.tag + ":" + c.who() + ":" + c.registry.length;
}
console.log(tagOf(One), tagOf(Deep));

// The same where both the factory's class and the one over it are made in
// a function, once a call.
function local(n: number): string {
  const Base = base("local" + n);
  class Inner extends Base {
    static n = n;
    static both(): string {
      return this.tag + "=" + this.n;
    }
  }
  return Inner.both() + " " + Inner.who() + " " + Inner.create().hello();
}
console.log(local(1), "|", local(2));
