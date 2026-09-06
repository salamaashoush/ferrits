export class Base {
  value: number;
  constructor(value: number) { this.value = value; }
  read(): number { return this.value; }
}

export class Holder<T> {
  value: T;
  constructor(value: T) { this.value = value; }
  read(): T { return this.value; }
}

export { Holder as RenamedHolder };
