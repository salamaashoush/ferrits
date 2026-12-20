import { createHash } from "node:crypto";
import { computeSHA256 } from "@ferrits/raylib/raylib";

let failures = 0;
for (const size of [0, 1, 55, 56, 57, 58, 59, 60, 63, 64, 119, 120, 121, 122, 123, 124]) {
  const data = new Uint8Array(size).fill(97);
  const words = computeSHA256(data);
  let got = "";
  for (const word of words) got += word.toString(16).padStart(8, "0");
  const want = createHash("sha256").update(data).digest("hex");
  if (got !== want) failures++;
  console.log(`${got === want ? "ok" : "FAIL"}  SHA256 of ${size} bytes`);
}
console.log(failures === 0 ? "gfx data: ok" : "gfx data: FAIL");
if (failures) process.exit(1);
