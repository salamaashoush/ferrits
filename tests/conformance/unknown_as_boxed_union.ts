// An `unknown` read as a union with a member the box holds tests for each
// and reads out the one it is.
const kept: unknown[] = [new ArrayBuffer(4), "salama", new ArrayBuffer(2)];
for (const v of kept) {
  const one = v as string | ArrayBuffer;
  console.log(typeof one === "string" ? one : one.byteLength);
}
