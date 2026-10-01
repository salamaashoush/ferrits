// An optional chain compared equal to a value that cannot be absent proves
// every base in front of it is there: `state?.hash === hash && state.complete`.

interface State { hash: string; complete: boolean; summary?: { n: number } }
function settled(state: State | undefined, hash: string): boolean {
  if (state?.hash !== hash || !state.complete) return false;
  return state.complete && (state?.hash === hash && state.hash.length > 0);
}
function fits(bytes: Uint8Array | undefined): boolean {
  return bytes?.[0] === 123 && bytes[bytes.length - 1] === 125;
}
function same(a: { ino: number }, b?: { ino: number; dev: number }): boolean {
  return a.ino === b?.ino && b.dev > 0;
}
const tuple: string[] | undefined = ["a", "b", "c", "d"];
console.log(settled(undefined, "h"), settled({ hash: "h", complete: true }, "h"), fits(new Uint8Array([123, 1, 125])), fits(undefined), same({ ino: 1 }, { ino: 1, dev: 2 }), tuple?.length === 4 && tuple[1]);
