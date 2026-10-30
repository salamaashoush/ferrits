// An HTTPS server, which is `node:http`'s with a record layer under it.
//
// `node:https` adds no protocol of its own here: the certificate belongs to the
// listener, every connection negotiates before its first request is read, and
// the handler is the same function `http.serve` takes. `https.reference.ts`
// beside this is the same program against node's own `https`, where the server
// is an `EventEmitter` and the response is an object filled in by hand.
//
// The client half is node's own TLS socket speaking HTTP/1.1, the same bytes
// as the reference's, so what the pair compares is the two servers.
import { serve } from "node:https";
import { createSecureContext, connect } from "node:tls";
import type { TLSSocket } from "node:tls";

// A server's `Request.url` is absolute, as the standard has it; these
// handlers route on the target the request line carried.
const pathOf = (req: Request) => {
  const url = new URL(req.url);
  return url.pathname + url.search;
};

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
const dec = new TextDecoder();

function once<T>(): { promise: Promise<T>; resolve: (v: T) => void } {
  let resolve!: (v: T) => void;
  const promise = new Promise<T>((res) => {
    resolve = res;
  });
  return { promise, resolve };
}

const ctx = createSecureContext({ cert: CERT, key: KEY });
const server = await serve(0, async (req) => {
  const body = req.method === "POST" ? await req.text() : "";
  return new Response("method=" + req.method + " target=" + pathOf(req) + " body=" + body, {
    headers: { "content-type": "text/plain" },
  });
}, "127.0.0.1", ctx);

function open(p: number): Promise<TLSSocket> {
  const w = once<TLSSocket>();
  const s = connect({ port: p, host: "127.0.0.1", ca: CERT, servername: "localhost" }, () =>
    w.resolve(s),
  );
  return w.promise;
}

// Everything the socket produces until it ends.
function drain(s: TLSSocket): Promise<string> {
  const w = once<string>();
  let text = "";
  s.on("data", (b: Buffer) => {
    text += dec.decode(new Uint8Array(b));
  });
  s.on("end", () => w.resolve(text));
  s.on("close", () => w.resolve(text));
  return w.promise;
}

async function ask(p: number, request: string): Promise<string> {
  const s = await open(p);
  const done = drain(s);
  s.write(Buffer.from(enc.encode(request)));
  const text = await done;
  s.destroy();
  return text;
}

function report(label: string, raw: string): void {
  const head = raw.slice(0, raw.indexOf("\r\n\r\n"));
  const body = raw.slice(raw.indexOf("\r\n\r\n") + 4);
  const lines = head.split("\r\n");
  let kind = "";
  for (const l of lines) {
    if (l.toLowerCase().startsWith("content-type:")) kind = l.slice(13).trim();
  }
  console.log(label, lines[0], "|", kind, "|", body);
}

report("get:", await ask(server.port,
  "GET /a HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"));
report("post:", await ask(server.port,
  "POST /b HTTP/1.1\r\nHost: localhost\r\nContent-Length: 7\r\nConnection: close\r\n\r\npayload"));

const s = await open(server.port);
let seen = "";
const w1 = once<string>();
const w2 = once<string>();
let stage = 1;
s.on("data", (b: Buffer) => {
  seen += dec.decode(new Uint8Array(b));
  if (stage === 1 && seen.includes("body=")) {
    stage = 2;
    w1.resolve(seen);
    seen = "";
  } else if (stage === 2 && seen.includes("body=")) {
    stage = 3;
    w2.resolve(seen);
  }
});
s.write(Buffer.from(enc.encode("GET /one HTTP/1.1\r\nHost: localhost\r\n\r\n")));
const first = await w1.promise;
s.write(Buffer.from(enc.encode("GET /two HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")));
const second = await w2.promise;
console.log("kept alive:", first.includes("target=/one"), second.includes("target=/two"));
s.destroy();

await server.close();
