// `node:tls`, written the way node's own documentation writes it: a server
// from `createServer` whose connections arrive as `secureConnection`, a client
// from `connect` that hears `secureConnect`, and both reading through `data`.
//
// The certificate below is self-signed for `localhost`, generated for this file
// and valid for a hundred years, and inline so the file is the whole case.
// What it pins is the handshake's outcome as each side reports it, the record
// layer carrying a write larger than one record, and the two ways a client
// refuses a server: a name the certificate does not carry, and a root it was
// not given.
import { createServer, connect } from "node:tls";
import type { TLSSocket } from "node:tls";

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

function once<T>(): { promise: Promise<T>; resolve: (v: T) => void; reject: (e: Error) => void } {
  let resolve!: (v: T) => void;
  let reject!: (e: Error) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

// One socket's worth of bytes, gathered out of `data` events. `read(buf)` over
// there answers whatever one read gave; here the first chunk is that answer.
function readOnce(s: TLSSocket): Promise<Uint8Array> {
  const w = once<Uint8Array>();
  const onData = (b: Buffer): void => {
    s.off("data", onData);
    s.pause();
    w.resolve(new Uint8Array(b));
  };
  s.on("data", onData);
  s.resume();
  return w.promise;
}

function subjectLine(pairs: Record<string, string>): string {
  let out = "";
  for (const [k, v] of Object.entries(pairs)) out += "/" + k + "=" + v;
  return out;
}

const accepted = once<TLSSocket>();
const server = createServer(
  { cert: CERT, key: KEY, ALPNProtocols: ["h2", "http/1.1"] },
  (s) => accepted.resolve(s),
);
const listening = once<number>();
server.listen(0, "127.0.0.1", () => {
  const a = server.address();
  listening.resolve(typeof a === "object" && a !== null ? a.port : 0);
});
const port = await listening.promise;

const connected = once<TLSSocket>();
const client = connect(
  { port, host: "127.0.0.1", ca: CERT, servername: "localhost", ALPNProtocols: ["http/1.1"] },
  () => connected.resolve(client),
);
client.on("error", (e) => connected.reject(e));
await connected.promise;
const peer = await accepted.promise;

const cert = client.getPeerCertificate();
console.log("protocol:", client.getProtocol());
console.log("alpn:", client.alpnProtocol, peer.alpnProtocol);
console.log("authorized:", client.authorized, (client.authorizationError ?? "").toString().length);
console.log("subject:", subjectLine(cert.subject as unknown as Record<string, string>));
console.log("issuer:", subjectLine(cert.issuer as unknown as Record<string, string>));
console.log("cipher is aes:", client.getCipher().name.includes("AES"));

client.write(Buffer.from(enc.encode("hello over tls")));
const got = await readOnce(peer);
console.log("server read:", got.length, dec.decode(got));

peer.write(Buffer.from(enc.encode("and back")));
const back = await readOnce(client);
console.log("client read:", back.length, dec.decode(back));

const big = new Uint8Array(40000);
for (let i = 0; i < big.length; i++) big[i] = i & 0xff;
const bulk = once<number>();
let total = 0;
const onBulk = (b: Buffer): void => {
  total += b.length;
  if (total >= big.length) {
    peer.off("data", onBulk);
    peer.pause();
    bulk.resolve(total);
  }
};
peer.on("data", onBulk);
peer.resume();
client.write(Buffer.from(big));
console.log("bulk:", await bulk.promise);

client.destroy();
peer.destroy();
server.close();

// The two verification failures, each of which is an `error` event here and a
// rejected promise over there.
async function refused(p: number, ca: string | undefined, servername: string): Promise<boolean> {
  const w = once<boolean>();
  const s = connect({ port: p, host: "127.0.0.1", ca, servername }, () => {
    s.destroy();
    w.resolve(false);
  });
  s.on("error", () => {
    s.destroy();
    w.resolve(true);
  });
  return w.promise;
}

const second = createServer({ cert: CERT, key: KEY }, (s) => s.on("error", () => {}));
second.on("tlsClientError", () => {});
const listening2 = once<number>();
second.listen(0, "127.0.0.1", () => {
  const a = second.address();
  listening2.resolve(typeof a === "object" && a !== null ? a.port : 0);
});
const port2 = await listening2.promise;
console.log("name mismatch refused:", await refused(port2, CERT, "other.test"));
console.log("unknown root refused:", await refused(port2, undefined, "localhost"));
second.close();
