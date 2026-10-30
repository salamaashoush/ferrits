// engine-lacks: node node:quic, which node's official builds leave out
//
// `node:quic` both ways over loopback: a raw bidirectional stream echoing a
// body larger than one flow-control window, and an HTTP/3 request answered
// with a header block, a body and trailers. The certificate is self-signed for
// `alpha.test`, generated for this file and valid for a hundred years.
import { createPrivateKey } from "node:crypto";
import { connect, listen } from "node:quic";
import type { QuicSession, QuicStream } from "node:quic";

const CERT = `-----BEGIN CERTIFICATE-----
MIIDJDCCAgygAwIBAgIUauWQMl0tWPsSA40vEV/dC+jHAZkwDQYJKoZIhvcNAQEL
BQAwFTETMBEGA1UEAwwKYWxwaGEudGVzdDAgFw0yNjEwMzAwNjE1NTNaGA8yMTI2
MTAwNjA2MTU1M1owFTETMBEGA1UEAwwKYWxwaGEudGVzdDCCASIwDQYJKoZIhvcN
AQEBBQADggEPADCCAQoCggEBAL8BeidSdnr7/ySGyheL5God3fcnyAOf4mo9g8zA
oJIbYocFmmAhbXAm7iBFR5p2oZ6DZO1zWbUg++q9ziBa9vCkwgfP8xgTFCMyitsx
WSQP9qh2/fpzvgqfsIXNlS+IA91CmZwhdM8bNaQh1lbSNOm/QuvwQ/NvK8i0kdtl
kGnzUoS5lXzEq14oOT+rW6DP5creedjdnUsPykPRLh/dp1kgseozxOiZlZsqWppx
DHig40zu/0uqlx+f1YGMvQQwJ992DKeEH9SNkDwYhtUsAGirRh80wtnB17sQSPan
m3STj+1uh/MNFEY1hkQRLgYJ5T7biv26uiOa3xLuJP40EbcCAwEAAaNqMGgwHQYD
VR0OBBYEFF9xSfTofCVh9fdkKu7Muv+eBq66MB8GA1UdIwQYMBaAFF9xSfTofCVh
9fdkKu7Muv+eBq66MA8GA1UdEwEB/wQFMAMBAf8wFQYDVR0RBA4wDIIKYWxwaGEu
dGVzdDANBgkqhkiG9w0BAQsFAAOCAQEAX/QAv3VOQmtp/4/a0tprg1wyiw60Plpv
Q09nFoRK++kpN7ces7VobAMwvcYfbGb0QSNtnnIniGZNR0Iu+5+NT6AhGQKNGSaV
F35FmyilXKLacHj1lNP28Z0I8PPwUWVyOId2vNMW8EpeE/Cb9Hqh8sQkJv7lDGxe
YJMMtAm91cKgemgVcnmjtUXqQdlFVuGxUOxjBSL6kQ7YwLKfNU+3b3fLtfSLshO3
pCryxkfbVzdzw79Ky8vJygXjWysCx+OaAKoHHTpNLQEjLT2fNykO/a1s75ggfNWZ
udj1UzV76II0dE30FVStGDC9WQfdC6WLEPXTBw0Ng4oFQnrDyPOZsg==
-----END CERTIFICATE-----`;
const KEY = `-----BEGIN PRIVATE KEY-----
MIIEvAIBADANBgkqhkiG9w0BAQEFAASCBKYwggSiAgEAAoIBAQC/AXonUnZ6+/8k
hsoXi+RqHd33J8gDn+JqPYPMwKCSG2KHBZpgIW1wJu4gRUeadqGeg2Ttc1m1IPvq
vc4gWvbwpMIHz/MYExQjMorbMVkkD/aodv36c74Kn7CFzZUviAPdQpmcIXTPGzWk
IdZW0jTpv0Lr8EPzbyvItJHbZZBp81KEuZV8xKteKDk/q1ugz+XK3nnY3Z1LD8pD
0S4f3adZILHqM8TomZWbKlqacQx4oONM7v9Lqpcfn9WBjL0EMCffdgynhB/UjZA8
GIbVLABoq0YfNMLZwde7EEj2p5t0k4/tbofzDRRGNYZEES4GCeU+24r9urojmt8S
7iT+NBG3AgMBAAECggEAEpjFY2xjI8CYTAlMRjRKdiMtTYHpNqJ2VstheJSCrbxj
1etE52TUdRhyk+Aa7h5ByHSuOsjsgYxSFWi119meHw+eN/OBDXrXZEE+BW8NvktI
Q95osQixhp2bVWkO7un1HQb90haXJbkA+oI0OQ94s7okUmN6F4q0k8iHm6RiW1D4
SYppaka/2Bfn/4zyTTzBCIhkl5olgK7ybau56KqVSB9wHxkJhxpm7uf59djHKChS
QyJ3xt/rssJHIF6/2Gd0FsXPiYfVCzWkg9khVbCoNYO9K5Y3sImQihOnvHLz++43
nW4SO0JJ4hxK0PRRJafMTyzhPKAF4g5M/5OGyXnTvQKBgQD661qvSd4G3i1U6fZM
KVoYMKLYdTPhaDvmgERB31afsVI8A+CrxrgBN8VTxWoGqrwp2hhfVpEN9JdHT/9C
k+gBjGY21PPNlT8zgZnzvMtiOOUaiWcsToBA5um32gznOtPJFuESTHB7YuUtw1HX
8ef9y1g0cD3+7X64BN2Qarf/FQKBgQDC349CVzCQ2OxN+Q8FvKAEy9nkiYpNYcUW
auKreBFEFpbnhnUzsxsGB5OcjeQ7Tpz3Txa6HYokug5YEn3DOUkBgVFWydYPfFWx
+IcZdv6TMz8gBjDY/HA2X8teLM4lvKIPKYHDxzw6xtyTROBIwM/QIQ1GUuotwgc/
btBCh8IgmwKBgGmQYtKkTRiumHvFAq4AJ7tNmvVeObl3VNwg0pa0E4mT3HkLWJZs
QDWi9Q3NXFH5urgQ3Xgev2ATqyGBcm7cMxuTqd0fsoKna7OLru1wXFCyhxCnBhUJ
4cNsYp/KyOrvQPK1AXPlXN1MOgcKyYAEcgnAZxeIsUxzNoDM6zo667YRAoGALdeb
gtax9REincEeOJJD7nzp+Com38dFLt3cDsxC+4p422Q1BAF5NPTpU6XJb+4xXLg9
N3ElgzhFkZBgB2Hde74pHUqD0cbE/gXh+iqU/pnKmsT6DsFrwE7Or4vIvvXeBcUU
4rJmx8jqMLa+MD8zY9mynr14m2UOgWyXD1+SWksCgYBCE2VsdAaHOcRIYcUlpzFN
jv27jkC9STYqRg4hyxKda07B5nUsQqm0kZ+y/O+3uyk9NHAcgTI/4pPb0ZaUBJ67
TkKgVEMTJsZE8cU96TBS7lqimiOVZxrDgm/NSdbSwRTSKagEPS72ECVhb7TP9udA
UHDjEhO6tR4PIJKJy/xJYA==
-----END PRIVATE KEY-----`;

const keys = createPrivateKey(KEY);
const certs = Buffer.from(CERT);

async function text(stream: QuicStream): Promise<string> {
  const decoder = new TextDecoder();
  let out = "";
  for await (const chunks of stream) for (const chunk of chunks) out += decoder.decode(chunk, { stream: true });
  return out + decoder.decode();
}

async function echo(): Promise<void> {
  const server = await listen((session: QuicSession) => {
    session.onstream = async (stream: QuicStream) => {
      const body = await text(stream);
      stream.setBody(body.toUpperCase());
    };
  }, { keys, certs, alpn: "echo", endpoint: { address: "127.0.0.1:0" } });
  const client = await connect(server.address!, { alpn: "echo", servername: "alpha.test", rejectUnauthorized: false });
  const info = await client.opened;
  console.log("echo protocol", info.protocol, info.servername);
  const big = "quic ".repeat(60000);
  const stream = await client.createBidirectionalStream({ body: big });
  const back = await text(stream);
  console.log("echo", back.length, back.slice(0, 10), back === big.toUpperCase());
  await client.close();
  await server.close();
}

async function h3(): Promise<void> {
  const server = await listen((session: QuicSession) => {
    session.onstream = (stream: QuicStream) => {
      stream.onheaders = (headers) => {
        stream.sendHeaders({ ":status": "200", "content-type": "text/plain", "x-path": String(headers[":path"]) });
        stream.writer.writeSync("hello over h3");
        stream.sendHeaders({ "x-trailer": "done" }, { terminal: true });
      };
    };
  }, { keys, certs, endpoint: { address: "127.0.0.1:0" } });
  const client = await connect(server.address!, { servername: "alpha.test", rejectUnauthorized: false });
  console.log("h3 protocol", (await client.opened).protocol);
  const stream = await client.createBidirectionalStream({
    headers: { ":method": "GET", ":scheme": "https", ":authority": "alpha.test", ":path": "/hello" },
  });
  let trailer = "";
  stream.ontrailers = (t) => {
    trailer = String(t["x-trailer"]);
  };
  const body = await text(stream);
  const head = stream.headers ?? {};
  console.log("h3", head[":status"], head["content-type"], head["x-path"], body, trailer);
  await client.close();
  await server.close();
}

await echo();
await h3();
