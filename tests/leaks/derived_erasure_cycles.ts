// The descriptor must retain the derived layout, including its cyclic fields.
class Base { text: string; constructor(text: string) { this.text = text; } }
class Derived extends Base { link: unknown = undefined; }
function erase(value: Base): unknown { return value; }
let sink = 0;
function cycle(i: number): void {
  const item = new Derived('owned-' + i);
  const value = erase(item);
  item.link = value;
  if (value instanceof Derived) sink += value.text.length;
  try { JSON.parse('{'); } catch (error) {
    if (error instanceof SyntaxError) {
      error.cause = error;
      sink += error.name.length;
    }
  }
}
const turns = Number(process.argv[2] ?? '500');
for (let i = 0; i < turns; i++) cycle(i);
console.log(sink);
