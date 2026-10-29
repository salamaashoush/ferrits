// The algorithm a key was imported with, held in a `const` and handed to
// `sign` by name and to `verify` whole, as Hono signs its cookies.
const algorithm = { name: "HMAC", hash: "SHA-256" };
const encoder = new TextEncoder();
const key = await crypto.subtle.importKey("raw", encoder.encode("ashoush"), algorithm, false, ["sign", "verify"]);
const signature = await crypto.subtle.sign(algorithm.name, key, encoder.encode("salama"));
console.log(btoa(String.fromCharCode(...new Uint8Array(signature))));
console.log(await crypto.subtle.verify(algorithm, key, signature, encoder.encode("salama")));
console.log(await crypto.subtle.verify(algorithm, key, signature, encoder.encode("ashoush")));
export {};
