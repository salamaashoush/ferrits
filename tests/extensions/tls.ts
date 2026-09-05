// A TLS client and server over the promise-shaped sockets, which is what
// `node:tls` is here.
//
// The certificate below is self-signed for `localhost`, generated for this file
// and valid for a hundred years. It is inline rather than a fixture beside it
// so each half of the pair is one file, and it signs nothing but the loopback
// connection two lines further down.
//
// `tls.connect` answers the handshake rather than a socket that has not
// negotiated, for the reason `net/promises` answers a connected socket.
// `tls.reference.ts` beside this is the same program written against node's own
// event-shaped `tls`, and `just conformance` requires the two to print the same thing.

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

import { listen, connect, createSecureContext } from "node:tls";

const enc = new TextEncoder();
const dec = new TextDecoder();

const server = await listen(0, "127.0.0.1");
const ctx = createSecureContext({ cert: CERT, key: KEY, ALPNProtocols: ["h2", "http/1.1"] });

// The accept and the connect are both started before either is awaited: a
// handshake is two sides talking, so one that waits for the other to finish
// first waits for ever.
const accepting = server.accept(ctx);
const client = await connect(server.port, "127.0.0.1", {
  ca: CERT,
  servername: "localhost",
  ALPNProtocols: ["http/1.1"],
});
const peer = await accepting;

console.log("protocol:", client.protocol);
console.log("alpn:", client.alpnProtocol, peer.alpnProtocol);
console.log("authorized:", client.authorized, client.authorizationError.length);
console.log("subject:", client.peerSubject);
console.log("issuer:", client.peerIssuer);
console.log("cipher is aes:", client.cipher.includes("AES"));

// The bytes, both ways. What crosses is plaintext to the program and records
// on the wire, which is the whole of what the record layer is.
await client.write(enc.encode("hello over tls"));
const inbound = new Uint8Array(64);
const got = await peer.read(inbound);
console.log("server read:", got, dec.decode(inbound.subarray(0, got)));

await peer.write(enc.encode("and back"));
const back = await client.read(inbound);
console.log("client read:", back, dec.decode(inbound.subarray(0, back)));

// A larger message than one record holds, so the reassembly is exercised
// rather than assumed.
const big = new Uint8Array(40000);
for (let i = 0; i < big.length; i++) big[i] = i & 0xff;
const writing = client.write(big);
let total = 0;
const chunk = new Uint8Array(8192);
while (total < big.length) {
  const n = await peer.read(chunk);
  if (n === 0) break;
  total += n;
}
await writing;
console.log("bulk:", total);

await client.close();
await peer.close();
await server.close();

// A name the certificate does not carry must not verify, and neither must a
// chain whose root was never handed over. The server's side of each is awaited
// too, because the client walking away is a failure there and a rejection
// nobody looks at is an unhandled one.
async function refused(port: number, ca: string, servername: string): Promise<boolean> {
  try {
    await connect(port, "127.0.0.1", { ca, servername });
    return false;
  } catch (e) {
    return e instanceof Error;
  }
}

async function ignore(p: Promise<TLSSocket>): Promise<void> {
  try {
    const s = await p;
    await s.close();
  } catch {
    // The client refused the certificate, so this side sees the alert.
  }
}

const second = await listen(0, "127.0.0.1");
const s1 = ignore(second.accept(ctx));
console.log("name mismatch refused:", await refused(second.port, CERT, "other.test"));
await s1;
const s2 = ignore(second.accept(ctx));
console.log("unknown root refused:", await refused(second.port, "", "localhost"));
await s2;
await second.close();
