// The same round trip under bun. Bun has no UDP surface of its own beyond
// `node:dgram`, so this is the same program as the node one rather than bun's
// emulation of somebody else's API being measured against its own.
import dgram from "node:dgram";

const N = 100000;
const SIZE = 64;
const payload = Buffer.alloc(SIZE, 65);

const echo = dgram.createSocket("udp4");
const client = dgram.createSocket("udp4");

echo.on("message", (msg, rinfo) => {
  echo.send(msg, rinfo.port, rinfo.address);
});

let n = 0;
let sum = 0;
let start = 0;
let echoPort = 0;

client.on("message", (msg) => {
  sum += msg.length;
  n++;
  if (n === N) {
    console.log("pingpong:" + (Date.now() - start));
    console.log("check:" + sum);
    echo.close();
    client.close();
    return;
  }
  client.send(payload, echoPort, "127.0.0.1");
});

echo.bind(0, "127.0.0.1", () => {
  echoPort = echo.address().port;
  client.bind(0, "127.0.0.1", () => {
    start = Date.now();
    client.send(payload, echoPort, "127.0.0.1");
  });
});
