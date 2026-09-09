// Capturing both bindings forces the copies below to cross owning global slots.
const original: Record<string, string> = { value: 'owned-' + (process.argv[2] ?? 'x') };
let current = original;
function replace(): void { current = { value: 'replacement' }; }
function read(): string | undefined { return original.value; }
replace();
console.log(read(), current.value);

const text = 'text-' + (process.argv[2] ?? 'x');
let textCopy = text;
const list = [text];
let listCopy = list;
const object = { text };
let objectCopy = object;
function replaceCopies(): void {
  textCopy = 'changed';
  listCopy = ['changed'];
  objectCopy = { text: 'changed' };
}
function originals(): void { console.log(text, list[0], object.text); }
replaceCopies();
originals();
console.log(textCopy, listCopy[0], objectCopy.text);

let nullable: { text: string } | undefined = object;
function replaceNullable(): void { nullable = undefined; }
replaceNullable();
originals();
console.log(nullable);
export {};
