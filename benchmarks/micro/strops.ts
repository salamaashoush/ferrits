// Reading a string, which is what parsing a header, a path and a query all
// are.
//
// Every one of these is a method a server calls per request, and each was
// written to be correct rather than measured: `indexOf` anchors on the first
// byte, `slice` borrows the parent's buffer, and the case maps decide per code
// point. The corpus is ASCII because a header is, and long enough that a fixed
// cost per call is not what is being measured.
const LINE =
  "GET /api/v2/users/1042/messages?limit=50&order=desc HTTP/1.1 " +
  "Host: example.com Accept: application/json Connection: keep-alive";
const N = 60000;
let sink = 0;

for (let i = 0; i < 2000; i++) sink += LINE.indexOf("Accept");
sink = 0;

const start = Date.now();
for (let i = 0; i < N; i++) {
  sink += LINE.indexOf("Accept");
  sink += LINE.lastIndexOf("=");
  sink += LINE.includes("keep-alive") ? 1 : 0;
  sink += LINE.startsWith("GET ") ? 2 : 0;
  sink += LINE.endsWith("alive") ? 4 : 0;
  sink += LINE.slice(4, 50).length;
  sink += LINE.substring(0, 3).length;
  sink += LINE.charCodeAt(i % 100);
  sink += LINE.toUpperCase().length;
  sink += LINE.toLowerCase().length;
  sink += LINE.split(" ").length;
  sink += LINE.replace("example.com", "acme.test").length;
  sink += LINE.replaceAll("e", "3").length;
  sink += LINE.trim().length;
  sink += ("" + i).padStart(8, "0").length;
}
console.log("strops:" + (Date.now() - start));
console.log("check:" + sink);
