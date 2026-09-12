// A class method's overload set decides what a call answers, as a
// function's does. `make("knob")` is a `Knob` by the overload it matched and
// a `Widget` by the implementation's signature, and the implementation's is
// the one with a body to call; the call still answers the overload's, which
// is what lets `document.createElement("button")` be an `HTMLButtonElement`.
class Widget {
  readonly kind: string;
  constructor(kind: string) {
    this.kind = kind;
  }
  describe(): string {
    return this.kind;
  }
}

class Knob extends Widget {
  turn(): string {
    return `${this.kind} turned`;
  }
}

class Panel {
  make(kind: "knob"): Knob;
  make(kind: string): Widget;
  make(kind: string): Widget {
    return kind === "knob" ? new Knob(kind) : new Widget(kind);
  }
}

const panel = new Panel();
const knob = panel.make("knob");
console.log(knob.turn());
const plain = panel.make("label");
console.log(plain.describe());
