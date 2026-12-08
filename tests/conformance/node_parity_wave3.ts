// tsc-diverges: TS2724 -- `@types/node` does not yet declare Node 26's `crypto.createMac`.
// tsc-diverges: TS2339 -- `@types/node` does not yet declare `zlib.ZSTD_*` top-level constants.
// tsc-diverges: TS2551 -- `@types/node` suggests `ZstdCompress`/`ZstdDecompress` for `zlib.ZSTD_COMPRESS`/`ZSTD_DECOMPRESS`.
//
// Wave 3 Node.js parity: `node:util` (`debug`), `node:zlib` (63 `ZSTD_*` top-level
// constants matching `zlib.constants`), and `node:crypto` (`generateKeyPair`,
// `createMac`, `secureHeapUsed`, `setFips`).

import * as util from "node:util";
import zlib from "node:zlib";
import {
  createHmac,
  createMac,
  generateKeyPair,
  getFips,
  secureHeapUsed,
  setFips,
  sign,
  verify,
} from "node:crypto";

// 1. node:util.debug (1-arg, 2-arg lazy callback, and identity with debuglog)
console.log("util.debug === util.debuglog:", util.debug === util.debuglog);
const dbg = util.debug("wave3-test-disabled");
console.log("util.debug enabled:", dbg.enabled);
dbg("should not print %s", "anything");
let cbCalls = 0;
const dbg2 = util.debug("wave3-test-cb", (_fn) => {
  cbCalls++;
});
console.log("util.debug cb before:", cbCalls);
dbg2("first");
dbg2("second");
console.log("util.debug cb after:", cbCalls, dbg2.enabled);

// 2. node:zlib top-level ZSTD_* constants match zlib.constants and Node 26
console.log(
  "zlib ZSTD basics:",
  zlib.ZSTD_CLEVEL_DEFAULT,
  zlib.ZSTD_COMPRESS,
  zlib.ZSTD_DECOMPRESS,
  zlib.ZSTD_e_continue,
  zlib.ZSTD_e_flush,
  zlib.ZSTD_e_end,
);
console.log(
  "zlib ZSTD strategies:",
  zlib.ZSTD_fast,
  zlib.ZSTD_dfast,
  zlib.ZSTD_greedy,
  zlib.ZSTD_lazy,
  zlib.ZSTD_lazy2,
  zlib.ZSTD_btlazy2,
  zlib.ZSTD_btopt,
  zlib.ZSTD_btultra,
  zlib.ZSTD_btultra2,
);
console.log(
  "zlib ZSTD params:",
  zlib.ZSTD_c_compressionLevel,
  zlib.ZSTD_c_windowLog,
  zlib.ZSTD_c_strategy,
  zlib.ZSTD_c_checksumFlag,
  zlib.ZSTD_c_nbWorkers,
  zlib.ZSTD_d_windowLogMax,
);
console.log(
  "zlib ZSTD errors:",
  zlib.ZSTD_error_no_error,
  zlib.ZSTD_error_GENERIC,
  zlib.ZSTD_error_corruption_detected,
  zlib.ZSTD_error_dstSize_tooSmall,
  zlib.ZSTD_error_noForwardProgress_inputEmpty,
);
console.log(
  "zlib ZSTD matches constants:",
  zlib.ZSTD_CLEVEL_DEFAULT === zlib.constants.ZSTD_CLEVEL_DEFAULT,
  zlib.ZSTD_COMPRESS === zlib.constants.ZSTD_COMPRESS,
  zlib.ZSTD_DECOMPRESS === zlib.constants.ZSTD_DECOMPRESS,
  zlib.ZSTD_c_nbWorkers === zlib.constants.ZSTD_c_nbWorkers,
  zlib.ZSTD_error_memory_allocation === zlib.constants.ZSTD_error_memory_allocation,
);

// 3. node:crypto.secureHeapUsed & setFips(false)
const heap = secureHeapUsed();
console.log("secureHeapUsed:", heap.total, heap.used, Number.isNaN(heap.utilization), heap.min);
setFips(false);
console.log("getFips after setFips(false):", getFips());

// 4. node:crypto.createMac (HMAC and RFC 8439 Poly1305)
const secret = Buffer.from("wave3-hmac-secret-key");
const macHex = createMac("hmac", secret, { digest: "sha256" })
  .update("hello ")
  .update("world")
  .final("hex");
const hmacHex = createHmac("sha256", secret).update("hello world").digest("hex");
console.log("createMac hmac match:", macHex === hmacHex, macHex);

const macBuf = createMac("HMAC", secret, { digest: "sha256" }).update("hello world").final();
console.log("createMac hmac buf:", Buffer.isBuffer(macBuf), macBuf.toString("hex") === hmacHex);

// RFC 8439 Section 2.5.2 Poly1305 test vector
const polyKey = Buffer.from(
  "85d6be7857556d337f4452fe42d506a80103808afb0db2fd4abff6af4149f51b",
  "hex",
);
const polyTag = createMac("poly1305", polyKey)
  .update("Cryptographic Forum ")
  .update("Research Group")
  .final("hex");
console.log("createMac poly1305 rfc8439:", polyTag);

// Finalized MAC refuses further update/final
const finalizedMac = createMac("hmac", secret, { digest: "sha256" });
finalizedMac.update("x");
finalizedMac.final("hex");
let finalizedThrew = false;
try {
  finalizedMac.final("hex");
} catch (e) {
  finalizedThrew = e instanceof Error;
}
console.log("createMac double final threw:", finalizedThrew);

// Invalid MAC name throws
let badMacThrew = false;
try {
  createMac("not-a-mac", secret);
} catch (e) {
  badMacThrew = e instanceof TypeError;
}
console.log("createMac invalid threw:", badMacThrew);

// 5. node:crypto.generateKeyPair (async callback, sequential for deterministic output)
async function testGenerateKeyPair(): Promise<void> {
  // Ed25519 2-arg form (KeyObject)
  const edOrder: string[] = [];
  await new Promise<void>((resolve, reject) => {
    generateKeyPair("ed25519", (err, pub, priv) => {
      if (err) {
        reject(err);
        return;
      }
      edOrder.push("callback");
      const msg = Buffer.from("wave3-ed25519-msg");
      const sig = sign(null, msg, priv);
      const ok = verify(null, msg, pub, sig);
      console.log("generateKeyPair ed25519:", pub.type, pub.asymmetricKeyType, priv.type, priv.asymmetricKeyType, ok);
      resolve();
    });
    edOrder.push("sync");
  });
  console.log("generateKeyPair async order:", edOrder.join(","));

  // X25519 3-arg form with empty options
  await new Promise<void>((resolve, reject) => {
    generateKeyPair("x25519", {}, (err, pub, priv) => {
      if (err) {
        reject(err);
        return;
      }
      console.log("generateKeyPair x25519:", pub.type, pub.asymmetricKeyType, priv.type, priv.asymmetricKeyType);
      resolve();
    });
  });

  // EC P-256
  await new Promise<void>((resolve, reject) => {
    generateKeyPair("ec", { namedCurve: "P-256" }, (err, pub, priv) => {
      if (err) {
        reject(err);
        return;
      }
      console.log("generateKeyPair ec:", pub.type, pub.asymmetricKeyType, priv.type, priv.asymmetricKeyType);
      resolve();
    });
  });

  // RSA 2048
  await new Promise<void>((resolve, reject) => {
    generateKeyPair("rsa", { modulusLength: 2048 }, (err, pub, priv) => {
      if (err) {
        reject(err);
        return;
      }
      console.log("generateKeyPair rsa:", pub.type, pub.asymmetricKeyType, priv.type, priv.asymmetricKeyType);
      resolve();
    });
  });

  // Ed25519 with PEM encoding
  await new Promise<void>((resolve, reject) => {
    generateKeyPair(
      "ed25519",
      {
        publicKeyEncoding: { type: "spki", format: "pem" as const },
        privateKeyEncoding: { type: "pkcs8", format: "pem" as const },
      },
      (err, pub, priv) => {
        if (err) {
          reject(err);
          return;
        }
        const pubStr = pub as string;
        const privStr = priv as string;
        console.log(
          "generateKeyPair pem:",
          typeof pubStr,
          pubStr.startsWith("-----BEGIN PUBLIC KEY-----"),
          typeof privStr,
          privStr.startsWith("-----BEGIN PRIVATE KEY-----"),
        );
        resolve();
      },
    );
  });

  // Ed25519 with DER encoding
  await new Promise<void>((resolve, reject) => {
    generateKeyPair(
      "ed25519",
      {
        publicKeyEncoding: { type: "spki", format: "der" as const },
        privateKeyEncoding: { type: "pkcs8", format: "der" as const },
      },
      (err, pub, priv) => {
        if (err) {
          reject(err);
          return;
        }
        console.log(
          "generateKeyPair der:",
          Buffer.isBuffer(pub),
          pub.length > 0,
          Buffer.isBuffer(priv),
          priv.length > 0,
        );
        resolve();
      },
    );
  });
}

await testGenerateKeyPair();
