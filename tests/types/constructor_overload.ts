// A class's constructor overloads say which argument lists `new X` accepts,
// as a method's do. The implementation is the only one of them with a body
// to run and its parameters are the object's layout, so it takes the union
// and the tail of it is optional; what a call may write is the signatures
// above it, which is what lets a DOM class be made either over a handle the
// page answered or from the standard's own arguments.
class Handle {
  readonly id: number;
  constructor(id: number) {
    this.id = id;
  }
}

interface Init {
  bubbles?: boolean;
}

class Signal {
  readonly handle: Handle;
  readonly name: string;
  constructor(handle: Handle);
  constructor(name: string, init?: Init);
  constructor(a: Handle | string, init?: Init) {
    if (typeof a === "string") {
      this.name = a;
      this.handle = new Handle(a.length + (init?.bubbles === true ? 100 : 0));
    } else {
      this.name = "over a handle";
      this.handle = a;
    }
  }
}

// A derived class declares both again: a base's construction is not
// inherited under the derived name, and the handle one has to stay reachable
// for the narrowing `from` does.
class Chime extends Signal {
  constructor(handle: Handle);
  constructor(name: string, init?: Init);
  constructor(a: Handle | string, init?: Init) {
    if (typeof a === "string") {
      super(a, init);
    } else {
      super(a);
    }
  }
  static from(s: Signal): Chime {
    return new Chime(s.handle);
  }
}

const made = new Signal("tick", { bubbles: true });
console.log(`${made.name} ${made.handle.id}`);
const over = new Signal(new Handle(7));
console.log(`${over.name} ${over.handle.id}`);
const bare = new Signal("tock");
console.log(`${bare.name} ${bare.handle.id}`);
const chime = Chime.from(made);
console.log(`${chime.name} ${chime.handle.id}`);
