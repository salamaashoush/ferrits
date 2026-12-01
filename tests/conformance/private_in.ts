class Secret {
  #val: number;
  static #tag = "secret";

  constructor(v: number) {
    this.#val = v;
  }

  #double(): number {
    return this.#val * 2;
  }

  static isSecret(x: unknown): boolean {
    return #val in x && #double in x;
  }

  static readIfSecret(x: object): number {
    if (#val in x) {
      return x.#double();
    }
    return -1;
  }

  static isStaticBrand(): boolean {
    return #tag in Secret;
  }

  static checkStaticOnOther(): string {
    return `${#tag in Secret} ${#tag in SubSecret} ${#tag in Other} ${#tag in new Secret(1)}`;
  }
}

class SubSecret extends Secret {
  constructor(v: number) {
    super(v);
  }
}

class Other {
  #val = 99;
  getVal(): number {
    return this.#val;
  }
}

const s = new Secret(21);
const sub = new SubSecret(5);
const other = new Other();
const plain = { val: 1 };

console.log(Secret.isSecret(s), Secret.isSecret(sub), Secret.isSecret(other), Secret.isSecret(plain));
console.log(Secret.readIfSecret(s), Secret.readIfSecret(sub), Secret.readIfSecret(other), Secret.readIfSecret(plain));
console.log(Secret.isStaticBrand(), Secret.checkStaticOnOther());

function tryCheck(x: unknown): string {
  try {
    return String(Secret.isSecret(x));
  } catch (e) {
    return e instanceof TypeError ? "TypeError" : "other";
  }
}

console.log(tryCheck(null), tryCheck(undefined), tryCheck(42), tryCheck("hi"), tryCheck(true));
