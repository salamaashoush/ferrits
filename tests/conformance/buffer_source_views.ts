// Any view or buffer where WebCrypto and `TextDecoder` read bytes: a
// `Uint16Array` is its bytes, and `ArrayBufferView` is the range it names.
function decode(v: NodeJS.ArrayBufferView) {
  return new TextDecoder().decode(v);
}
console.log(decode(new Uint16Array([0x6173, 0x616c])), decode(new TextEncoder().encode("ashoush")));

async function sign(secret: string | NodeJS.BufferSource) {
  const raw = typeof secret === "string" ? new TextEncoder().encode(secret) : secret;
  const key = await crypto.subtle.importKey("raw", raw, { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
  const signature = await crypto.subtle.sign("HMAC", key, new TextEncoder().encode("salama"));
  return new Uint8Array(signature).slice(0, 4).join(",");
}
const secrets: (string | NodeJS.BufferSource)[] = ["ashoush", new Uint16Array([0x6173, 0x6873]), new TextEncoder().encode("ashoush").buffer];
for (const s of secrets) console.log(await sign(s));
export {};
