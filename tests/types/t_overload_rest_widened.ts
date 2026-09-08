// An interface of call signatures one of which has a rest: the widest is
// the union per fixed position, reading a rest's element past its fixed
// ones, and a rest that is the union of the rests' elements. One entry
// packing what is past the fixed positions takes both calls, which is how
// `sql` is a template tag `(strings, ...args)` beside `(value: string)`.
interface Tag {
  (first: number, ...rest: Array<number>): string
  (value: string): string
}
const tag: Tag = ((first: number | string, ...rest: Array<number>): string =>
  typeof first === "string" ? `id:${first}` : `${first}#${rest.length}:${rest.join("|")}`) as Tag;
const a: string = tag(1, 2, 3);
const b: string = tag("name");
const c: string = tag(7);
console.log(a, b, c);
