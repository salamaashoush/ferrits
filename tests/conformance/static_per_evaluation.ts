// A class written in a function is evaluated each time the function runs,
// and each evaluation is a class of its own: its static initialisers and
// static blocks run there, in order, and its statics are its own, so two
// classes made by one factory count separately. A static body reaches what
// that evaluation captured.
export {};

function make(tag: string, start: number) {
  let made = 0;
  return class {
    static tag = tag;
    static hits = start;
    static ratio = 0.5;
    static log: string[] = [];
    static {
      this.log.push("init:" + tag);
      made += 1;
    }
    static hit(): number {
      this.hits += 1;
      return this.hits;
    }
    static describe(): string {
      return tag + "#" + this.hits + "@" + made;
    }
    static scale(by: number): number {
      this.ratio *= by;
      return this.ratio;
    }
    static get summary(): string {
      return this.tag + ":" + this.log.length;
    }
    static create() {
      made += 1;
      return new this();
    }
    v = tag.length;
  };
}

const A = make("a", 0);
const B = make("bb", 10);
console.log(A.tag, B.tag, A === B);
console.log(A.hit(), A.hit(), B.hit());
console.log(A.describe(), B.describe());
console.log(A.scale(3), B.scale(5), A.ratio, B.ratio);
console.log(A.log.join(","), B.log.join(","));
console.log(A.summary, B.summary);
console.log(A.create().v, B.create().v, A.describe(), B.describe());
A.log.push("later");
A.tag = "A2";
console.log(A.summary, B.summary);

// A class declaration in a function is the same, and names itself.
function declared(seed: number): number {
  class Local {
    static total = seed;
    static names: string[] = ["x"];
    static add(n: number): number {
      Local.total += n;
      return this.total;
    }
    static size(): number {
      return Local.names.length + this.names.length;
    }
  }
  Local.add(1);
  Local.names.push("y");
  return Local.add(2) + Local.size();
}
console.log(declared(1), declared(100));

// An initialiser may read a static written before it, through the name the
// class expression gives itself.
function named(): string {
  const Top = class Named {
    static n = 3;
    static twice = Named.n * 2;
    static more(): number {
      return this.n + Named.twice;
    }
  };
  return Top.n + " " + Top.twice + " " + Top.more();
}
console.log(named());

const Plain = class {
  static n = 5;
  static label = "plain";
  static both(): string {
    return this.label + this.n;
  }
};
console.log(Plain.n, Plain.both());

function counterClass() {
  return class {
    static count = 0;
    static inc(): number {
      return ++this.count;
    }
  };
}
const counts: number[] = [];
for (let i = 0; i < 3; i++) {
  const C = counterClass();
  C.inc();
  counts.push(C.inc() + i);
}
console.log(counts.join(","));

// A static that is a generator or `async` reaches the same captures and
// statics across its suspensions.
function stepping(tag: string) {
  return class {
    static count = 1;
    static *each(): Generator<string> {
      yield tag;
      this.count += 1;
      yield tag + this.count;
    }
    static async load(): Promise<string> {
      await Promise.resolve();
      return tag + ":" + this.count;
    }
  };
}
const S = stepping("s");
const T = stepping("t");
console.log([...S.each()].join(","), [...T.each()].join(","), S.count, T.count);
S.load().then((s) => console.log(s));
