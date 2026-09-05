// engines-only: `http2.serve` takes a handler that answers a `Response`, and
// node's server is an `EventEmitter` whose `stream` event carries a duplex.
// This is the same program written that way, which is what an engine can run.
//
// bun-diverges: the two engines order `getDefaultSettings`'s eight keys
// differently, and the program prints the object, so the order is part of the
// observable result. bun answers them in the order RFC 9113 numbers the
// settings, which puts `maxConcurrentStreams` third and `maxHeaderListSize`
// before `maxHeaderSize`; node answers a different order of its own. The
// values agree. tsllvm answers node's, which is what the contract names.
//
// The reference for `http2.ts`. Every await over there is a listener and a
// promise built by hand here: a request is a stream that emits `response` and
// then `data`, the status arrives as a pseudo-header in an object, and the
// server answers by calling `respond` and then `end`. The output has to be
// identical, which is what pins the semantics against a real engine.
import { createSecureServer, connect, getDefaultSettings } from "node:http2";
import type { ClientHttp2Session, ServerHttp2Stream } from "node:http2";
import type { AddressInfo } from "node:net";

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


const enc = new TextEncoder();

function once<T>(): { promise: Promise<T>; resolve: (v: T) => void } {
  let resolve!: (v: T) => void;
  const promise = new Promise<T>((res) => {
    resolve = res;
  });
  return { promise, resolve };
}

const server = createSecureServer({ cert: CERT, key: KEY });
server.on("stream", (stream: ServerHttp2Stream, headers) => {
  const method = String(headers[":method"]);
  const target = String(headers[":path"]);
  let body = "";
  stream.on("data", (c: Buffer) => {
    body += c.toString();
  });
  stream.on("end", () => {
    if (target === "/missing") {
      stream.respond({ ":status": 404 });
      stream.end("gone");
      return;
    }
    if (target === "/stream") {
      stream.respond({ ":status": 200, "content-type": "text/plain" });
      for (let n = 1; n <= 5; n++) {
        stream.write("chunk" + String(n) + " ");
      }
      stream.end();
      return;
    }
    stream.respond({ ":status": 200, "content-type": "text/plain" });
    stream.end("method=" + method + " target=" + target + " body=" + body);
  });
});
const listening = once<number>();
server.listen(0, "127.0.0.1", () => {
  listening.resolve((server.address() as AddressInfo).port);
});
const port = await listening.promise;

const s: ClientHttp2Session = connect("https://127.0.0.1:" + port, { ca: CERT });
await new Promise<void>((resolve) => s.on("connect", () => resolve()));

// What `request` answers over there: the status, the headers and the whole
// body, gathered here out of two events.
function ask(method: string, path: string, body?: Uint8Array): Promise<{
  status: number;
  type: string;
  length: string | null;
  text: string;
}> {
  return new Promise((resolve) => {
    const req = s.request({ ":method": method, ":path": path });
    let status = 0;
    let type = "";
    let length: string | null = null;
    let text = "";
    req.on("response", (h) => {
      status = Number(h[":status"]);
      type = String(h["content-type"] ?? "");
      const cl = h["content-length"];
      length = cl === undefined ? null : String(cl);
    });
    req.on("data", (c: Buffer) => {
      text += c.toString();
    });
    req.on("end", () => resolve({ status, type, length, text }));
    if (body) req.write(Buffer.from(body));
    req.end();
  });
}

const one = await ask("GET", "/hello");
const defaults = getDefaultSettings();
console.log("defaults:", JSON.stringify(defaults));

console.log("get:", one.status, one.type, "|", one.text);

const posted = await ask("POST", "/echo", enc.encode("payload"));
console.log("post:", posted.status, "|", posted.text);

const missing = await ask("GET", "/missing");
console.log("status:", missing.status, "|", missing.text);

const a = ask("GET", "/a");
const b = ask("GET", "/b");
const c = ask("GET", "/c");
const ra = await a;
const rb = await b;
const rc = await c;
console.log("multiplexed:", ra.status, rb.status, rc.status);
console.log("in order:", ra.text.includes("/a"), rb.text.includes("/b"),
            rc.text.includes("/c"));

const big = "x".repeat(100000);
const echoed = await ask("POST", "/big", enc.encode(big));
console.log("large body:", echoed.text.length, echoed.text.endsWith("x".repeat(20)));

const streamed = await ask("GET", "/stream");
console.log("streamed:", streamed.status, streamed.length, "|", streamed.text);

console.log("closed before:", s.closed);
await new Promise<void>((resolve) => s.close(() => resolve()));
console.log("closed after:", s.closed);
server.close();
