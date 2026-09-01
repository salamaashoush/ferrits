import crypto from "node:crypto";
const small = new Uint8Array(64); small.fill(0x61);
for (let i = 0; i < 100000; i++) crypto.hash("sha256", small);
const start = Date.now();
let sink = 0;
for (let i = 0; i < 2000000; i++) sink += crypto.hash("sha256", small).length;
console.log("hash_small:" + (Date.now() - start));
console.log("check:" + sink);
