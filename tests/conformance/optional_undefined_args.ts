// An `undefined` at an optional parameter is the argument left off, as
// TypeScript's optional parameter takes it: the default where it is absent,
// the value where it is present.
function cut(blob: string, exec: boolean) {
  return blob.slice(2, exec ? -"-exec".length : undefined);
}
console.log(cut("abcdef-exec", true), cut("abcdef-exec", false));
function join(chunks: Uint8Array[], total?: number) {
  return Buffer.concat(chunks, total).length;
}
console.log(join([new Uint8Array(3), new Uint8Array(2)]), join([new Uint8Array(3), new Uint8Array(2)], 4));
const s = "hello";
const end: number | undefined = undefined;
console.log(s.substring(1, end), s.indexOf("l", undefined));
