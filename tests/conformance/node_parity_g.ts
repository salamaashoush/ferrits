// Wave G: Node.js Parity (`node:crypto`, `node:fs`, `node:zlib`, `node:process`, `node:buffer`)
import * as crypto from "node:crypto";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import * as zlib from "node:zlib";

// --- node:crypto ---
console.log("crypto constants:", crypto.constants.RSA_PKCS1_OAEP_PADDING, crypto.constants.TLS1_3_VERSION, crypto.constants.SSL_OP_NO_TLSv1_2, crypto.constants.POINT_CONVERSION_UNCOMPRESSED);
console.log("crypto fips:", crypto.getFips());
const hk = crypto.hkdfSync("sha256", "key", "salt", "info", 16);
console.log("hkdfSync:", Buffer.from(hk).toString("hex"));
const hk32 = crypto.hkdfSync("sha256", Buffer.from("ikm"), Buffer.from("salt"), Buffer.from("context"), 42);
console.log("hkdfSync42:", Buffer.from(hk32).toString("hex"));

const u7 = crypto.randomUUIDv7();
console.log("uuidv7 format:", u7.length, u7[14], "89ab".includes(u7[19]!));

const fillBuf = new Uint8Array(16);
crypto.randomFillSync(fillBuf, 4, 8);
console.log("randomFillSync head/tail zero:", fillBuf[0] === 0 && fillBuf[3] === 0 && fillBuf[12] === 0 && fillBuf[15] === 0);

console.log("randomBytes len:", crypto.randomBytes(8).length);
console.log("getHashes has sha256:", crypto.getHashes().includes("sha256"));
console.log("getCiphers has aes-256-gcm:", crypto.getCiphers().includes("aes-256-gcm"));
console.log("getCurves has prime256v1:", crypto.getCurves().includes("prime256v1"));
console.log("getCipherInfo aes-256-gcm:", JSON.stringify(crypto.getCipherInfo("aes-256-gcm")));
console.log("getCipherInfo aes-128-cbc:", JSON.stringify(crypto.getCipherInfo("aes-128-cbc")));

const secretKey = crypto.generateKeySync("aes", { length: 128 });
console.log("generateKeySync aes-128:", secretKey.type, secretKey.symmetricKeySize);

// Cipheriv + setAutoPadding(false) with exact 16-byte block
const key16 = Buffer.from("0123456789abcdef");
const iv16 = Buffer.from("fedcba9876543210");
const plain16 = Buffer.from("0123456789abcdef");
const enc = crypto.createCipheriv("aes-128-cbc", key16, iv16).setAutoPadding(false);
const ct = Buffer.concat([enc.update(plain16), enc.final()]);
const dec = crypto.createDecipheriv("aes-128-cbc", key16, iv16).setAutoPadding(false);
const pt = Buffer.concat([dec.update(ct), dec.final()]);
console.log("aes-128-cbc nopad:", ct.length, pt.toString("utf8"));

// --- node:zlib constants ---
console.log(
  "zlib constants:",
  zlib.constants.DEFLATE,
  zlib.constants.INFLATE,
  zlib.constants.GZIP,
  zlib.constants.GUNZIP,
  zlib.constants.DEFLATERAW,
  zlib.constants.INFLATERAW,
  zlib.constants.UNZIP,
  zlib.constants.Z_DEFAULT_LEVEL,
  zlib.constants.Z_DEFAULT_WINDOWBITS,
  zlib.constants.Z_DEFAULT_MEMLEVEL,
  zlib.constants.Z_DEFAULT_CHUNK,
);

// --- node:fs constants & helpers ---
console.log(
  "fs UV constants:",
  fs.constants.UV_FS_COPYFILE_EXCL,
  fs.constants.UV_DIRENT_FILE,
  fs.constants.UV_DIRENT_DIR,
  fs.constants.UV_FS_SYMLINK_DIR,
);

const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), "ferrits-wave-g-"));
const tmpFile = path.join(tmpRoot, "a.txt");
fs.writeFileSync(tmpFile, "hello world!");
const fd = fs.openSync(tmpFile, "r+");

const dispDir = fs.mkdtempDisposableSync(path.join(os.tmpdir(), "ferrits-wave-g-disp-"));
const dispPath = dispDir.path;
console.log("mkdtempDisposableSync exists before:", fs.existsSync(dispPath));
dispDir.remove();
console.log("mkdtempDisposableSync exists after:", fs.existsSync(dispPath));

// --- node:buffer copyBytesFrom & inspect ---
const u16 = new Uint16Array([0x0102, 0x0304, 0x0506]);
const copied = Buffer.copyBytesFrom(u16, 1, 2);
console.log("copyBytesFrom:", copied.length, copied.toString("hex"));

// --- node:process ---
console.log(
  "process.features:",
  typeof process.features.tls,
  typeof process.features.ipv6,
  typeof process.features.tls_alpn,
  typeof process.features.tls_sni,
  typeof process.sourceMapsEnabled,
);

// Async callbacks
await new Promise<void>((resolve) => {
  crypto.hkdf("sha256", "key", "salt", "info", 16, (err, derived) => {
    console.log("hkdf async:", err === null, Buffer.from(derived).toString("hex"));
    crypto.pbkdf2("password", "salt", 10, 16, "sha256", (err2, dk) => {
      console.log("pbkdf2 async:", err2 === null, dk.toString("hex"));
      fs.exists(tmpFile, (ex) => {
        console.log("fs.exists:", ex);
        fs.fstat(fd, (err3, st) => {
          console.log("fs.fstat:", err3 === null, st.size);
          const b1 = Buffer.alloc(5);
          const b2 = Buffer.alloc(6);
          fs.readv(fd, [b1, b2], 0, (err4, bytesRead) => {
            console.log("fs.readv:", err4 === null, bytesRead, b1.toString("utf8"), b2.toString("utf8"));
            fs.ftruncate(fd, 5, (err5) => {
              console.log("fs.ftruncate:", err5 === null, fs.readFileSync(tmpFile, "utf8"));
              fs.closeSync(fd);
              fs.rmSync(tmpRoot, { recursive: true, force: true });
              resolve();
            });
          });
        });
      });
    });
  });
});
