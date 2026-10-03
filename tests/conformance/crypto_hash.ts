// `crypto.hash` digests a string or bytes and answers hex where the encoding
// is left off, a `Buffer` for `"buffer"`, and any other encoding as written.
import * as crypto from "node:crypto";
const text = "hello world";
const bytes = new TextEncoder().encode(text);
console.log(crypto.hash("sha256", text));
console.log(crypto.hash("sha1", bytes, "hex"));
console.log(crypto.hash("md5", text, "base64"), crypto.hash("md5", bytes, "base64url"));
const buf = crypto.hash("sha256", text, "buffer");
console.log(buf.length, buf[0], Buffer.isBuffer(buf), buf.subarray(0, 4));
const enc: BufferEncoding = text.length > 3 ? "latin1" : "hex";
console.log(crypto.hash("sha256", bytes, enc).length);
