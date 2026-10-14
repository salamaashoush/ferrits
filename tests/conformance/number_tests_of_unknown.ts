// `Number.isInteger` and the three beside it, asked of a value that may not
// be a number.
//
// Each answers `false` for anything that is not one, a string that spells a
// number included, so a value of unknown type is asked which it is first.
function whole(value: unknown, max: number): boolean {
  return Number.isInteger(value) && (value as number) >= 0 && (value as number) <= max;
}
const either: string | number | boolean = Date.now() > 0 ? 7 : "x";
console.log(whole(3, 5), whole(3.5, 5), whole("3", 5), whole(null, 5), whole(undefined, 5), whole([3], 5), whole(9, 5));
console.log(Number.isInteger(either), Number.isFinite(either), Number.isNaN(either as unknown), Number.isSafeInteger(JSON.parse("9007199254740993")));
export {};
