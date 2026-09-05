// engines-only: the same conversation as `websocket_tls.ts`, with both halves
// written out.
//
// Node has neither a WebSocket server nor a client that can be told which
// certificate to trust, so both ends here are `tls` sockets speaking RFC 6455
// by hand: the handshake is one SHA-1 and one base64 and the framing is a
// two-byte header, a length in one of three widths and a four-byte mask. A
// client masks and a server does not, which is what the two `mask` arguments
// below are.
import tls from "node:tls";
import crypto from "node:crypto";

const CERT = `-----BEGIN CERTIFICATE-----
MIIDJzCCAg+gAwIBAgIUZ02/OJKpt0f+GX5IzlsIFyG//cswDQYJKoZIhvcNAQEL
BQAwFDESMBAGA1UEAwwJbG9jYWxob3N0MCAXDTI2MDkwMTA0MjQ1NloYDzIxMjYw
ODA4MDQyNDU2WjAUMRIwEAYDVQQDDAlsb2NhbGhvc3QwggEiMA0GCSqGSIb3DQEB
AQUAA4IBDwAwggEKAoIBAQCI73A0bgaUrzWYmX3NxuYXcs0ZL0+cCDG9gsKiOvmE
McAUibwFfDw9kjjfH57Gs4ifWwwNcDRg2Qu5YoZZVAR63ObzfINzHO2+xHGxzm1o
m1TTffzUM1Hzi+es9nFWere0pDTKJYfYdH3AVz4CIzwnPfQTQBlAgooO5x93cXpY
/L8uiJvIryiL/KYi7ovC0b0N8LrByQ+9s1QVoEhPOq2vH78wt7QvAqtEDAhebpI2
WMw3Qw9x4XbTpeLlgXGgFApzuKnoTUJfAmqvEx6EgB/HEO5ms8n2uxJj8Hdffmt3
v87pnsGW1Z+azXNAACNqMsjGsUcnh6B/SL+zGcv7ULUhAgMBAAGjbzBtMB0GA1Ud
DgQWBBSop7cCxYRLalI/M8zwpa0ROdE7mDAfBgNVHSMEGDAWgBSop7cCxYRLalI/
M8zwpa0ROdE7mDAPBgNVHRMBAf8EBTADAQH/MBoGA1UdEQQTMBGCCWxvY2FsaG9z
dIcEfwAAATANBgkqhkiG9w0BAQsFAAOCAQEAPybhD5FDTSbW7il5Myx4PQLNQ0rN
PLQcykAYz1mxRQvuyNmDO31UfuP4foO5Fwdc88AvAKzNkKAO9Rgh+hVL/rT5Iwm8
VWYLgWrMdYe9W8HxhhvNEoqIiOAdNocq56f9kARbp6pf6gD8B/KfrwXD5V096R/p
t5MXdN0amYmLbJZc3LdEjfk+8n36KIAAokVxqVpSrGaEJgrUmxd2tAs6/VIyJQzP
vpmrbeRRsXuQj1JTWNW35tNwKk+cB5kORV3sgLCyi8eFTo+U2ExXlFWo1G/A5B0j
+rKC7yB37WrKbMRto7ehv6Jcp1YAeUdZPchNiP3QbU5+7rLSwMtn5VdyqQ==
-----END CERTIFICATE-----`;

const KEY = `-----BEGIN PRIVATE KEY-----
MIIEvAIBADANBgkqhkiG9w0BAQEFAASCBKYwggSiAgEAAoIBAQCI73A0bgaUrzWY
mX3NxuYXcs0ZL0+cCDG9gsKiOvmEMcAUibwFfDw9kjjfH57Gs4ifWwwNcDRg2Qu5
YoZZVAR63ObzfINzHO2+xHGxzm1om1TTffzUM1Hzi+es9nFWere0pDTKJYfYdH3A
Vz4CIzwnPfQTQBlAgooO5x93cXpY/L8uiJvIryiL/KYi7ovC0b0N8LrByQ+9s1QV
oEhPOq2vH78wt7QvAqtEDAhebpI2WMw3Qw9x4XbTpeLlgXGgFApzuKnoTUJfAmqv
Ex6EgB/HEO5ms8n2uxJj8Hdffmt3v87pnsGW1Z+azXNAACNqMsjGsUcnh6B/SL+z
Gcv7ULUhAgMBAAECggEACZV5127kmVnCmQm+cygFaO+5KMGVw02+2XeCPXjTh4E0
jdtupD2j47VNCK9oXUTUfj67kwyJhfEQRSspoa05MQuD7dexmt1pSwLpvYWSmmcr
YoVSAYdj/XU1w6EYoUeufX9JTeVJjYiTAo1jQs1fg5RDoGifO9NxwTBDlLMFr/Of
tRylWh7LmQWbfscGFHiSH4tvd2NPTww3dZGe9jj/ww5BQX7vHLN9INCogsrJ9YP5
FQnXYUjwppOYSMqGbRTC4jBGu8PaP2yG/JrQnCPECPauiJcqRNQhbbO0O0/WRwrE
sLaR34lLW+OIvw8UwYJWPpBDkN/mKWI3BD+lyKcOtwKBgQDAoIThqiasSgwGk926
0TZdLrt2P6iNfy/LRGuukyI18814Rpkk2++Y5toMiEsn0jT0Vb16RJ/jShGIIgZf
0GOQWXviYXDfHiaFl4gXiRsS2iVX8grQzdEP0Ko7gs4I8LRMKyWughzvr2ip1xCL
tmG2Fal/04gxFJ0JZjG7g2Ca/wKBgQC1/G/1KajOkl9AOEuySONsJOLQbeq92Zha
FjGfRzWABEkF0uZ7QKkFHqH4hLhMaZhC8jkf+7lL5uIi39NCRywX0guJ/emH3B8n
OyS/zkS3YYIyRHSS4CG0jz+dUW81zQ73pwbXX/cU2r1j07a4pR+pIPq2Hvp5qTcD
00FXzqtP3wKBgF70QczEBYBUmAz+AwU+cGAK01n9E2d81OCMf9B0sx6JajXqB0AG
MtvaoI4g+XtNwdDYGykUfwSZ1H6Y1y+QGCRmGA2GHw+9WxvrkKiZa4Eli9cId5Bq
hK4ZHHFtj4cUsKwDcPXPKdh1TVC7tWpJo20QzJc4fSBEmwyxFb7rikmdAoGAVMH0
ds9nQoZjfGp7vtY5rXVkecSnrrI4RcTOaatlnHDifabjF4Ze8fZ5Y2CU4WnQs2VS
+7VmcJZgvfNW1iiFvbZjD2rFqDP6AnCGRhrQYEQ2uiitznY63HhXHXL/A6S0kt0k
z4xvbDQQPv0svcSSAVhNzCKTb7RC3jI23alwmisCgYBwWZ/TXIY8XG3BfuyQRJ8h
zCkNnoZXuMqHAOpb4HT+HjoLRVY1TZksuO5UURq+Az2bfreVz72Ce11z7RzemGQa
wIP7C3aoW4wBm2nUHr1UF+OVlTNLZDjBLLWEQNL5VH+lpR+EoRv8xSI8Lh181n1L
POXvJD7TtmDdRTg91hRiKg==
-----END PRIVATE KEY-----`;

const dec = new TextDecoder();
const enc = new TextEncoder();
const GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

let serverCode = -1;
let clientCode = -1;
let clientReason = "";

function bothClosed(): void {
  if (serverCode < 0 || clientCode < 0) {
    return;
  }
  console.log("server close " + String(serverCode));
  console.log("client close " + String(clientCode) + " " + clientReason);
  server.close();
}

function frame(op: number, payload: Uint8Array, mask: boolean): Buffer {
  const n = payload.length;
  const bit = mask ? 0x80 : 0;
  let head: number[];
  if (n < 126) {
    head = [0x80 | op, bit | n];
  } else {
    head = [0x80 | op, bit | 126, (n >> 8) & 0xff, n & 0xff];
  }
  const body = Buffer.from(payload);
  if (!mask) {
    return Buffer.concat([Buffer.from(head), body]);
  }
  const key = crypto.randomBytes(4);
  for (let i = 0; i < body.length; i++) {
    body[i] = body[i]! ^ key[i & 3]!;
  }
  return Buffer.concat([Buffer.from(head), key, body]);
}

// One whole frame out of `buf`, or null. Answers what is left over as well, so
// the caller can carry it into the next read.
function take(buf: Buffer): { op: number; body: Buffer; rest: Buffer } | null {
  if (buf.length < 2) {
    return null;
  }
  const op = buf[0]! & 0x0f;
  const masked = (buf[1]! & 0x80) !== 0;
  let len = buf[1]! & 0x7f;
  let at = 2;
  if (len === 126) {
    if (buf.length < 4) {
      return null;
    }
    len = buf.readUInt16BE(2);
    at = 4;
  }
  let key: Buffer = Buffer.alloc(0);
  if (masked) {
    if (buf.length < at + 4) {
      return null;
    }
    key = buf.subarray(at, at + 4);
    at += 4;
  }
  if (buf.length < at + len) {
    return null;
  }
  const body = Buffer.from(buf.subarray(at, at + len));
  if (masked) {
    for (let i = 0; i < body.length; i++) {
      body[i] = body[i]! ^ key[i & 3]!;
    }
  }
  return { op, body, rest: buf.subarray(at + len) };
}

const server = tls.createServer({ cert: CERT, key: KEY }, (sock) => {
  let buf: Buffer = Buffer.alloc(0);
  let shaken = false;
  sock.on("data", (chunk: Buffer) => {
    buf = Buffer.concat([buf, chunk]);
    if (!shaken) {
      const end = buf.indexOf("\r\n\r\n");
      if (end < 0) {
        return;
      }
      const head = buf.subarray(0, end).toString("latin1");
      buf = buf.subarray(end + 4);
      const rows = head.split("\r\n");
      const target = (rows[0] ?? "").split(" ")[1] ?? "";
      let key = "";
      for (const row of rows.slice(1)) {
        const at = row.indexOf(":");
        if (at > 0 && row.slice(0, at).trim().toLowerCase() === "sec-websocket-key") {
          key = row.slice(at + 1).trim();
        }
      }
      const accept = crypto.createHash("sha1").update(key + GUID).digest("base64");
      sock.write(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: " +
          accept + "\r\n\r\n",
      );
      shaken = true;
      console.log("server upgrade " + target + " state=1");
    }
    for (;;) {
      const got = take(buf);
      if (!got) {
        return;
      }
      buf = got.rest;
      if (got.op === 0x8) {
        serverCode = got.body.length >= 2 ? got.body.readUInt16BE(0) : 1005;
        sock.end();
        bothClosed();
        return;
      }
      if (got.op === 0x1) {
        const text = dec.decode(got.body);
        console.log("server text " + text);
        sock.write(frame(0x1, enc.encode("over tls: " + text), false));
        const reason = enc.encode("said enough");
        const close = Buffer.concat([Buffer.from([0x03, 0xe8]), Buffer.from(reason)]);
        sock.write(frame(0x8, close, false));
      }
    }
  });
});

server.on("listening", () => {
  const addr = server.address();
  const port = addr === null || typeof addr === "string" ? 0 : addr.port;
  const key = crypto.randomBytes(16).toString("base64");
  const expect = crypto.createHash("sha1").update(key + GUID).digest("base64");
  const sock = tls.connect(
    { port, host: "127.0.0.1", ca: CERT, servername: "localhost" },
    () => {
      sock.write(
        "GET /secure HTTP/1.1\r\nHost: 127.0.0.1:" + String(port) +
          "\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: " +
          key + "\r\nSec-WebSocket-Version: 13\r\n\r\n",
      );
    },
  );
  let buf: Buffer = Buffer.alloc(0);
  let shaken = false;
  let closed = false;
  sock.on("data", (chunk: Buffer) => {
    buf = Buffer.concat([buf, chunk]);
    if (!shaken) {
      const end = buf.indexOf("\r\n\r\n");
      if (end < 0) {
        return;
      }
      const head = buf.subarray(0, end).toString("latin1");
      buf = buf.subarray(end + 4);
      if (!head.includes(expect)) {
        console.log("client error the server's Sec-WebSocket-Accept did not match the key");
        server.close();
        return;
      }
      shaken = true;
      console.log("client open state=1");
      sock.write(frame(0x1, enc.encode("hello"), true));
    }
    for (;;) {
      const got = take(buf);
      if (!got) {
        return;
      }
      buf = got.rest;
      if (got.op === 0x1) {
        console.log("client text " + dec.decode(got.body));
      }
      if (got.op === 0x8 && !closed) {
        closed = true;
        clientCode = got.body.length >= 2 ? got.body.readUInt16BE(0) : 1005;
        clientReason = got.body.length > 2 ? dec.decode(got.body.subarray(2)) : "";
        sock.write(frame(0x8, Buffer.from([0x03, 0xe8]), true));
        bothClosed();
      }
    }
  });
});

server.listen(0, "127.0.0.1");
export {};
