// HTTP/2, both halves, over the TLS that is already here.
//
// The protocol is nghttp2's: HPACK, framing and flow control are a protocol
// rather than a binding, and `runtime/vendor/NOTICE` carries the licence and
// the size that chose it. What this file exercises is the two ends meeting:
// the server accepts a TLS connection whose ALPN chose `h2`, runs the same
// handler `http.serve` takes, and the client multiplexes three requests down
// one socket.
//
// `http2.reference.ts` beside this is the same program against node's own
// `http2`, where a session is an `EventEmitter` and a request is a duplex
// stream, and `just conformance` requires the two to print the same thing.
import { readFileSync } from "node:fs";
import { listen, createSecureContext } from "node:tls";
import { serve, connect, getDefaultSettings } from "node:http2";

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


// The protocol's own defaults, which every session starts from and which node
// reports whatever its own sessions then submit. Eight fields, six numbers and
// two booleans, so it is an object built at the call rather than a record: a
// record's fields are all eight bytes so the runtime can lay one out without
// knowing the shape.
const defaults = getDefaultSettings();
console.log("defaults:", JSON.stringify(defaults));

const enc = new TextEncoder();

const ctx = createSecureContext({ cert: CERT, key: KEY, ALPNProtocols: ["h2"] });
const listener = await listen(0, "127.0.0.1");
const server = serve(listener, async (req) => {
  const body = req.method === "POST" ? await req.text() : "";
  if (pathOf(req) === "/missing") return new Response("gone", { status: 404 });
  // A body nobody knows the length of, which is what the deferred data
  // provider is for: nghttp2 asks for bytes whenever it has room, which is
  // more often than a stream has any, so the frame is deferred and the chunk
  // that arrives is what resumes it. Answering zero instead would be read as
  // the end of the body.
  if (pathOf(req) === "/stream") {
    let n = 0;
    const chunks = new ReadableStream<Uint8Array>({
      pull(controller) {
        n++;
        if (n > 5) {
          controller.close();
          return;
        }
        controller.enqueue(enc.encode("chunk" + String(n) + " "));
      },
    });
    return new Response(chunks, { headers: { "content-type": "text/plain" } });
  }
  return new Response("method=" + req.method + " target=" + pathOf(req) + " body=" + body, {
    headers: { "content-type": "text/plain" },
  });
}, ctx);

const s = await connect("127.0.0.1", server.port, { ca: CERT });

// One request, whole.
const one = await s.request("GET", "/hello");
console.log("get:", one.status, one.headers.get("content-type"), "|", await one.text());

// A body on the way out, which is a DATA frame rather than a header.
const posted = await s.request("POST", "/echo", enc.encode("payload"));
console.log("post:", posted.status, "|", await posted.text());

// A status the handler chose.
const missing = await s.request("GET", "/missing");
console.log("status:", missing.status, "|", await missing.text());

// Three at once down one socket, which is the whole of what HTTP/2 is for:
// all three are started before any is awaited.
const a = s.request("GET", "/a");
const b = s.request("GET", "/b");
const c = s.request("GET", "/c");
const ra = await a;
const rb = await b;
const rc = await c;
console.log("multiplexed:", ra.status, rb.status, rc.status);
console.log("in order:", (await ra.text()).includes("/a"), (await rb.text()).includes("/b"),
            (await rc.text()).includes("/c"));

// A body larger than one frame, so the framing and the flow control are
// exercised rather than assumed.
const big = "x".repeat(100000);
const echoed = await s.request("POST", "/big", enc.encode(big));
const back = await echoed.text();
console.log("large body:", back.length, back.endsWith("x".repeat(20)));

// A body of unknown length, which carries no `content-length` and ends with
// the END_STREAM flag rather than with a framing of its own.
const streamed = await s.request("GET", "/stream");
console.log("streamed:", streamed.status, streamed.headers.get("content-length"),
            "|", await streamed.text());

console.log("closed before:", s.closed);
await s.close();
console.log("closed after:", s.closed);
await server.close();
