class Handle {
  readonly name: string;
  constructor(name: string) { this.name = name; }
  [Symbol.dispose](): void { console.log("closed", this.name); }
}

function work(): void {
  using first = new Handle("first");
  using second = new Handle("second");
  console.log("body", first.name, second.name);
}

function early(): string {
  using held = new Handle("held");
  return held.name;
}

work();
console.log("returned", early());
{
  using absent = null;
  console.log("absent", absent);
}
