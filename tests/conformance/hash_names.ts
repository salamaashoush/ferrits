// The names node's OpenSSL takes for each digest, in any case, for both a
// hash and an HMAC. A name for a digest this build has no implementation of
// is refused by name, which `sha3-256` is here and is not in node.
import { createHash, createHmac } from "node:crypto";

const names = [
  "SHA256", "Sha-512", "sha2-384", "RSA-SHA224", "sha512-256", "sha-512/256", "SHA2-512/256",
  "sha256WithRSAEncryption", "md5-sha1", "ssl3-sha1", "RSA-MD5", "sha-1",
];
for (const n of names) {
  console.log(n, createHash(n).update("x").digest("hex"), createHmac(n, "k").update("x").digest("hex"));
}
