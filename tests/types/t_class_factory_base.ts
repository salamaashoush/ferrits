// A base that is a call rather than a name. What the base is comes from the
// value: the factory's own returns name the class where its body is here, and
// the construct signature says what it makes where no body is. Both a module
// class and one inside a function go through the same answer.
class Base {
  readonly key: string;
  constructor(k: string) { this.key = k; }
  describe(): string { return "base:" + this.key; }
}

function defined(): typeof Base { return Base; }
const held: () => typeof Base = defined;

class FromCall extends defined() {
  constructor() { super("call"); }
  describe(): string { return "call:" + this.key; }
}

class FromHeld extends held() {
  constructor() { super("held"); }
}

function local(): string {
  class Inner extends defined() {
    constructor() { super("inner"); }
    describe(): string { return "inner:" + this.key; }
  }
  return new Inner().describe();
}

const c = new FromCall();
const h = new FromHeld();
console.log(c.key, c.describe(), c instanceof Base);
console.log(h.key, h.describe(), h instanceof Base, local());
