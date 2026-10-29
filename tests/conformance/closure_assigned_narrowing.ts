// A variable a callback assigns is read at its declared type where its own
// initializer would narrow it: `tsc` keeps `undefined` from the declaration
// across the awaited call and reads the test after it as `never`, and what
// runs is the buffer the callback stored.
async function hash(text: string): Promise<string | null> {
  let result: ArrayBuffer | undefined = undefined;
  const digest = async (data: Uint8Array<ArrayBuffer>) => {
    result = await crypto.subtle.digest("SHA-1", data);
  };
  await digest(new TextEncoder().encode(text));
  if (!result) return null;
  return Array.from(new Uint8Array(result), (x) => x.toString(16).padStart(2, "0")).join("");
}
console.log(await hash("salama"), await hash("ashoush"));

function counter(): number {
  let seen: number | undefined = undefined;
  const bump = () => {
    seen = (seen ?? 0) + 1;
  };
  bump();
  bump();
  return seen ?? -1;
}
console.log(counter());
export {};
