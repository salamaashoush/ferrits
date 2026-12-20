// R2 Wave 3 conformance: `node:crypto` RSA `publicEncrypt`/`privateDecrypt`/
// `privateEncrypt`/`publicDecrypt` and `node:worker_threads` `resourceLimits`.

import {
  constants,
  generateKeyPairSync,
  privateDecrypt,
  privateEncrypt,
  publicDecrypt,
  publicEncrypt,
} from "node:crypto";
import { Worker, resourceLimits } from "node:worker_threads";

const { publicKey, privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
const other = generateKeyPairSync("rsa", { modulusLength: 2048 });
const ed = generateKeyPairSync("ed25519");

const pubPem = publicKey.export({ format: "pem", type: "spki" });
const privPem = privateKey.export({ format: "pem", type: "pkcs8" });

const msg = Buffer.from("hello RSA world from ferrits!");

// 1. Default OAEP-SHA1 with KeyObject
const enc1 = publicEncrypt(publicKey, msg);
const dec1 = privateDecrypt(privateKey, enc1);
console.log("oaep-sha1 keyobj:", Buffer.isBuffer(enc1), enc1.length, Buffer.isBuffer(dec1), dec1.toString("utf8"));

// 2. Default OAEP-SHA1 with PEM strings and Buffers
const enc2 = publicEncrypt(pubPem, msg);
const dec2 = privateDecrypt(privPem, enc2);
console.log("oaep-sha1 pem:", dec2.toString("utf8"));

const enc2b = publicEncrypt(Buffer.from(pubPem, "utf8"), msg);
const dec2b = privateDecrypt(Buffer.from(privPem, "utf8"), enc2b);
console.log("oaep-sha1 pem buf:", dec2b.toString("utf8"));

// 3. OAEP-SHA256
const enc3 = publicEncrypt({ key: publicKey, oaepHash: "sha256" }, msg);
const dec3 = privateDecrypt({ key: privateKey, oaepHash: "sha256" }, enc3);
console.log("oaep-sha256:", dec3.toString("utf8"));

// 4. OAEP-SHA256 with oaepLabel (matching succeeds, wrong label fails)
const label = Buffer.from("context-label-v1");
const enc4 = publicEncrypt(
  { key: pubPem, padding: constants.RSA_PKCS1_OAEP_PADDING, oaepHash: "sha256", oaepLabel: label },
  msg,
);
const dec4 = privateDecrypt(
  { key: privPem, padding: constants.RSA_PKCS1_OAEP_PADDING, oaepHash: "sha256", oaepLabel: label },
  enc4,
);
console.log("oaep-sha256+label:", dec4.toString("utf8"));

let wrongLabelThrew = false;
try {
  privateDecrypt(
    { key: privateKey, oaepHash: "sha256", oaepLabel: Buffer.from("wrong-label") },
    enc4,
  );
} catch (e) {
  wrongLabelThrew = e instanceof Error;
}
console.log("wrong oaepLabel threw:", wrongLabelThrew);

// 5. RSA_PKCS1_PADDING for publicEncrypt / privateDecrypt
const encPkcs1 = publicEncrypt(
  { key: publicKey, padding: constants.RSA_PKCS1_PADDING },
  msg,
);
const decPkcs1 = privateDecrypt(
  { key: privateKey, padding: constants.RSA_PKCS1_PADDING },
  encPkcs1,
);
console.log("pkcs1 pub/priv:", encPkcs1.length, decPkcs1.toString("utf8"));

// 6. Empty buffer roundtrip
const encEmpty = publicEncrypt(publicKey, Buffer.alloc(0));
const decEmpty = privateDecrypt(privateKey, encEmpty);
console.log("empty roundtrip:", encEmpty.length, decEmpty.length);

// 7. publicEncrypt using privateKey directly
const encFromPriv = publicEncrypt(privateKey, msg);
const decFromPriv = privateDecrypt(privateKey, encFromPriv);
console.log("publicEncrypt with privateKey:", decFromPriv.toString("utf8"));

// 8. privateEncrypt / publicDecrypt with default RSA_PKCS1_PADDING (KeyObject & PEM)
const privEnc1 = privateEncrypt(privateKey, msg);
const pubDec1 = publicDecrypt(publicKey, privEnc1);
console.log("privateEncrypt/publicDecrypt keyobj:", Buffer.isBuffer(privEnc1), privEnc1.length, pubDec1.toString("utf8"));

const privEnc2 = privateEncrypt({ key: privPem, padding: constants.RSA_PKCS1_PADDING }, msg);
const pubDec2 = publicDecrypt({ key: pubPem, padding: constants.RSA_PKCS1_PADDING }, privEnc2);
console.log("privateEncrypt/publicDecrypt pem:", pubDec2.toString("utf8"));

const pubDecFromPriv = publicDecrypt(privateKey, privEnc1);
console.log("publicDecrypt with privateKey:", pubDecFromPriv.toString("utf8"));

// 9. Error cases: wrong keypair, corrupt ciphertext, wrong key type, non-RSA key
let wrongKeyDecThrew = false;
try {
  privateDecrypt(other.privateKey, enc1);
} catch (e) {
  wrongKeyDecThrew = e instanceof Error;
}
console.log("wrong key privateDecrypt threw:", wrongKeyDecThrew);

let corruptDecThrew = false;
try {
  const corrupt = Buffer.from(enc1);
  corrupt[0] = corrupt[0]! ^ 0xff;
  privateDecrypt(privateKey, corrupt);
} catch (e) {
  corruptDecThrew = e instanceof Error;
}
console.log("corrupt ciphertext privateDecrypt threw:", corruptDecThrew);

let wrongKeyPubDecThrew = false;
try {
  publicDecrypt(other.publicKey, privEnc1);
} catch (e) {
  wrongKeyPubDecThrew = e instanceof Error;
}
console.log("wrong key publicDecrypt threw:", wrongKeyPubDecThrew);

let pubInPrivDecThrew = false;
try {
  privateDecrypt(publicKey, enc1);
} catch (e) {
  pubInPrivDecThrew = e instanceof TypeError;
}
console.log("publicKey in privateDecrypt threw TypeError:", pubInPrivDecThrew);

let pubInPrivEncThrew = false;
try {
  privateEncrypt(publicKey, msg);
} catch (e) {
  pubInPrivEncThrew = e instanceof TypeError;
}
console.log("publicKey in privateEncrypt threw TypeError:", pubInPrivEncThrew);

let nonRsaThrew = false;
try {
  publicEncrypt(ed.publicKey, msg);
} catch (e) {
  nonRsaThrew = e instanceof Error;
}
console.log("non-RSA key threw:", nonRsaThrew);

// 10. node:worker_threads resourceLimits
console.log("main resourceLimits:", typeof resourceLimits, JSON.stringify(resourceLimits));

const w = new Worker(new URL("./workers/runtime_state.ts", import.meta.url));
console.log("worker resourceLimits before:", typeof w.resourceLimits === "object" && w.resourceLimits !== null);
await w.terminate();
console.log("worker resourceLimits after:", JSON.stringify(w.resourceLimits));
