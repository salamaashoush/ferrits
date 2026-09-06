const turns = Number(process.argv[2] ?? "500");
interface Readable { read(): string; }
function make(label: string): new (fail: boolean) => Readable {
  let count = 0;
  return class {
    constructor(fail: boolean) {
      if (fail) throw new Error(label);
    }
    read(): string { count += 1; return label + count; }
  };
}
function derived(label: string) {
  return class extends make(label) {
    label(): string { return label; }
  };
}
let total = 0;
for (let i = 0; i < turns; i++) {
  const C = derived("item-" + i);
  const first = new C(false);
  const second = new C(false);
  total += first.read().length + second.read().length + first.label().length;
  try { new C(true); } catch (error) {
    if (error instanceof Error) total += error.message.length;
  }
}
console.log(total);
