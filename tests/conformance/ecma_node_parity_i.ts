// Wave I: ECMAScript Atomics.waitAsync + Node.js `node:crypto` deep native parity
import * as crypto from "node:crypto";

// --- ES2024 Atomics.waitAsync ---
const sab = new SharedArrayBuffer(16);
const ia = new Int32Array(sab);
ia[0] = 42;

const w1 = Atomics.waitAsync(ia, 0, 99, 10);
console.log("waitAsync not-equal:", w1.async, await w1.value);

const w2 = Atomics.waitAsync(ia, 0, 42, 0);
console.log("waitAsync zero timeout:", w2.async, await w2.value);

const keepAlive = setTimeout(() => {}, 500);
const w3 = Atomics.waitAsync(ia, 0, 42, 15);
console.log("waitAsync async timeout:", w3.async, await w3.value);

const w4 = Atomics.waitAsync(ia, 0, 42, 2000);
setTimeout(() => {
  Atomics.notify(ia, 0, 1);
}, 15);
console.log("waitAsync notified:", w4.async, await w4.value);
clearTimeout(keepAlive);

// --- node:crypto scryptSync & scrypt ---
const sc1 = crypto.scryptSync("password", "salt", 32);
console.log("scryptSync default:", sc1.toString("hex"));
const sc2 = crypto.scryptSync("password", "salt", 16, { N: 1024, r: 8, p: 1 });
console.log("scryptSync custom:", sc2.toString("hex"));
const scAsync = await new Promise<Buffer>((resolve, reject) => {
  crypto.scrypt("password", "salt", 16, { N: 1024, r: 8, p: 1 }, (err, dk) => {
    if (err) reject(err);
    else resolve(dk);
  });
});
console.log("scrypt async match:", scAsync.equals(sc2));

// --- node:crypto Sign / Verify / sign / verify ---
const ecPair = crypto.generateKeyPairSync("ec", { namedCurve: "P-256" });
const signer = crypto.createSign("sha256");
signer.update("hello ");
signer.update("world");
const ecSig = signer.sign(ecPair.privateKey);
const verifier = crypto.createVerify("sha256");
verifier.update("hello world");
console.log("ECDSA verify ok:", verifier.verify(ecPair.publicKey, ecSig));
const badVerifier = crypto.createVerify("sha256");
badVerifier.update("tampered");
console.log("ECDSA verify tampered:", badVerifier.verify(ecPair.publicKey, ecSig));

const edPair = crypto.generateKeyPairSync("ed25519");
const edSig = crypto.sign(null, Buffer.from("ed25519 message"), edPair.privateKey);
console.log("Ed25519 verify ok:", crypto.verify(null, Buffer.from("ed25519 message"), edPair.publicKey, edSig));
console.log("Ed25519 verify tampered:", crypto.verify(null, Buffer.from("other"), edPair.publicKey, edSig));

// --- node:crypto diffieHellman (X25519) ---
const x1 = crypto.generateKeyPairSync("x25519");
const x2 = crypto.generateKeyPairSync("x25519");
const xs1 = crypto.diffieHellman({ privateKey: x1.privateKey, publicKey: x2.publicKey });
const xs2 = crypto.diffieHellman({ privateKey: x2.privateKey, publicKey: x1.publicKey });
console.log("X25519 shared secret match:", xs1.length, xs1.equals(xs2));

// --- node:crypto DiffieHellmanGroup ---
const dh1 = crypto.createDiffieHellmanGroup("modp1");
const dh2 = crypto.getDiffieHellman("modp1");
const dhPub1 = dh1.generateKeys();
const dhPub2 = dh2.generateKeys();
const dhSec1 = dh1.computeSecret(dhPub2);
const dhSec2 = dh2.computeSecret(dhPub1);
console.log("DH modp1 match:", dh1.getPrime().length, dh1.getGenerator("hex"), dhSec1.equals(dhSec2));

// --- node:crypto ECDH + convertKey ---
const ecdh1 = crypto.createECDH("prime256v1");
const ecdh2 = crypto.createECDH("prime256v1");
const ecPub1 = ecdh1.generateKeys();
const ecPub2 = ecdh2.generateKeys();
const ecSec1 = ecdh1.computeSecret(ecPub2);
const ecSec2 = ecdh2.computeSecret(ecPub1);
const compPub = crypto.ECDH.convertKey(ecPub1, "prime256v1", undefined, undefined, "compressed") as Buffer;
const uncompPub = crypto.ECDH.convertKey(compPub, "prime256v1", undefined, undefined, "uncompressed") as Buffer;
console.log("ECDH P-256 match:", ecSec1.length, ecSec1.equals(ecSec2), compPub.length, uncompPub.equals(ecPub1));

// --- node:crypto checkPrime & generatePrime ---
console.log("checkPrimeSync:", crypto.checkPrimeSync(2n), crypto.checkPrimeSync(17n), crypto.checkPrimeSync(18n), crypto.checkPrimeSync(104729n), crypto.checkPrimeSync(104730n));
const genP = crypto.generatePrimeSync(32, { bigint: true });
console.log("generatePrimeSync 32-bit prime:", crypto.checkPrimeSync(genP), genP > (1n << 31n));

// --- node:crypto X509Certificate ---
const certPem = [
  "-----BEGIN CERTIFICATE-----",
  "MIIBgzCCATWgAwIBAgIUAOKTRr548eWJ5YGJ79j4wicco0QwBQYDK2VwMCgxFDAS",
  "BgNVBAMMC2V4YW1wbGUuY29tMRAwDgYDVQQKDAdUZXN0T3JnMB4XDTI2MTIwNzE5",
  "NTE0NloXDTM2MTIwNDE5NTE0NlowKDEUMBIGA1UEAwwLZXhhbXBsZS5jb20xEDAO",
  "BgNVBAoMB1Rlc3RPcmcwKjAFBgMrZXADIQA8ZlO8JA8M2VaoB0HdR4Wr0FFZ7itU",
  "3uBevpFC5shK8KNxMG8wHQYDVR0OBBYEFLqTt/5VZBU8nYtJDWzSkmvsHgUzMA8G",
  "A1UdEwEB/wQFMAMBAf8wPQYDVR0RBDYwNIILZXhhbXBsZS5jb22CDCoudGVzdC5s",
  "b2NhbIERYWRtaW5AZXhhbXBsZS5jb22HBH8AAAEwBQYDK2VwA0EAUTAhiMAwH+Ez",
  "9g90KEGIcKZ/CSEtMXSixWtcjlqHiqFv+IJ6Avl58l3wOdTncl+9zXQgWtAtWmT4",
  "Up4VRQ0yBQ==",
  "-----END CERTIFICATE-----",
].join("\n");

const keyPem = [
  "-----BEGIN PRIVATE KEY-----",
  "MC4CAQAwBQYDK2VwBCIEIM0WSPO4qLAFwSuJkJj/TQ0Il3Aoeq5lkKGzEICIiPj/",
  "-----END PRIVATE KEY-----",
].join("\n");

const cert = new crypto.X509Certificate(certPem);
console.log("x509 subject:", JSON.stringify(cert.subject));
console.log("x509 issuer:", JSON.stringify(cert.issuer));
console.log("x509 san:", cert.subjectAltName);
console.log("x509 validFrom/To:", cert.validFrom, "|", cert.validTo);
console.log("x509 fp:", cert.fingerprint);
console.log("x509 fp256:", cert.fingerprint256);
console.log("x509 serial/ca/oid:", cert.serialNumber, cert.ca, cert.signatureAlgorithmOid);
console.log("x509 checks:", cert.checkHost("example.com"), cert.checkHost("sub.test.local"), cert.checkHost("bad.com"), cert.checkEmail("admin@example.com"), cert.checkIP("127.0.0.1"));
console.log("x509 verify/priv/issued:", cert.verify(cert.publicKey), cert.checkPrivateKey(crypto.createPrivateKey(keyPem)), cert.checkIssued(cert));
