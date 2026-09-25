// `typeof` over a generic function is the type its declaration spells, as
// `<T>(x: T) => T` written as a type would be. It used to be refused as
// naming nothing the file declares, which the function plainly is.
function first<T extends { length: number }>(items: T[]): T | undefined {
  return items[0];
}
type First = typeof first;
const callable: First extends (...a: never[]) => unknown ? true : false = true;
console.log(callable, first(["abc", "de"])?.length);
