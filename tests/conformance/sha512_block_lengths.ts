// SHA-512 and the digests built on its block function, over every length
// across several blocks and split at an odd point, so each path the rounds
// take (one block, several, a tail) is folded into one checked digest.
import { createHash } from "node:crypto";

for (const alg of ["sha512", "sha384", "sha512-256"]) {
  let acc = "";
  for (let n = 0; n < 1200; n += 7) {
    const b = new Uint8Array(n);
    for (let i = 0; i < n; i++) b[i] = (i * 131 + n) & 255;
    const h = createHash(alg);
    h.update(b.subarray(0, n >> 1));
    h.update(b.subarray(n >> 1));
    acc = createHash("sha256").update(acc + h.digest("hex")).digest("hex");
  }
  console.log(alg, acc);
}
