// An `async` function that says nothing of what it answers and returns a
// promise answers what the promise settles with: the promise is adopted.
async function one() {
  return Promise.resolve(1);
}
async function either(n: number) {
  if (n > 1) return Promise.resolve(n);
  return n;
}
async function key(secret: string) {
  return crypto.subtle.importKey("raw", new TextEncoder().encode(secret), { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
}
console.log((await one()) + 1, (await either(3)) + 1, (await either(0)) + 1);
const k = await key("salama");
console.log(k.type, k.extractable);
export {};
