// tsc-diverges: TS2339 -- `agent._sessionCache` is the field node's `https.Agent`
// keeps its sessions in, which its declarations leave out.
// `node:tls`'s choices a handshake makes before any byte of data: the
// certificate a server answers a name with, through `addContext` and through
// an asynchronous `SNICallback`; a client resuming the session it was handed,
// directly and through `https.Agent`'s cache; the ticket keys; and the
// protocol range, cipher list and curve a context is made with.
//
// The two certificates are self-signed for `alpha.test` and `beta.test`,
// generated for this file and valid for a hundred years.
import { createServer, connect, createSecureContext } from "node:tls";
import type { SecureVersion, TLSSocket } from "node:tls";
import * as https from "node:https";

const ALPHA_CERT = `-----BEGIN CERTIFICATE-----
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
const ALPHA_KEY = `-----BEGIN PRIVATE KEY-----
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
const BETA_CERT = `-----BEGIN CERTIFICATE-----
MIIDITCCAgmgAwIBAgIUG9G5L+y7WhAneLj1HCsmTaU/70swDQYJKoZIhvcNAQEL
BQAwFDESMBAGA1UEAwwJYmV0YS50ZXN0MCAXDTI2MTAzMDA2MTU1M1oYDzIxMjYx
MDA2MDYxNTUzWjAUMRIwEAYDVQQDDAliZXRhLnRlc3QwggEiMA0GCSqGSIb3DQEB
AQUAA4IBDwAwggEKAoIBAQCyzfGqYS1jZFAQncMhoEn7BgtFVP8Nh8Br/u1QgT+b
pAXDdkj+ge+kH0lTiTlbr39yAXUGeiKwwptOol9IQmr+vb1HduZlTiLwy4Q7+/zz
t0JZYPF4vmaeGxQgwZpOIC/6erFMQHdFO9kXDtgV4KmoGXEta410gz53GrlLWnGH
nb0XzadnblEULUbZD6vbz0VyETNTQl2x/3/lwDVJ4zcxoLcZYD5Z1dC86JPlJa5y
Y6v6hpsoM4y3xFZyQnXSLPakawzscqvn4egMrPeix2aRgG68ZhUikM+IqhinoWHr
xu4M2g3EF6sIgYqHtxss0aBTeZiB/aQp6zZs6Ck82L2VAgMBAAGjaTBnMB0GA1Ud
DgQWBBSnMv+tkmLFHgfWRYVRGKISfVpDSjAfBgNVHSMEGDAWgBSnMv+tkmLFHgfW
RYVRGKISfVpDSjAPBgNVHRMBAf8EBTADAQH/MBQGA1UdEQQNMAuCCWJldGEudGVz
dDANBgkqhkiG9w0BAQsFAAOCAQEAbgF6a9+vpoqGOWr3iNxfM6s0PQOOCv4m8hwE
ZBY1o5RewLuR5HYxaU62JyBdFDERrYDcMQKFQ4IPYFqg9iikeC9rKlv1M9f9a4OZ
r5iiugAx0HY/fPX0iEdNE6t6N0/lQyecsDVPlNCgToiVlgI0PXktSc8oza5bVT2s
s9zF6IlkHFi89nh9kqjN2p6+3fJ4Ayp/YEQq/KaFWQ4eAlJ6k7dUyAJRrUilaOjH
OsbvZpcOkro69jKFWRHRrgoLtiiubUjmQUo9iUd0e9tW95MbWW6tl/vVbytjOeVl
0kj8saejnzLHl7WNE/ziaRRuPFVvnqKFHshhEegoGdpUf4ELTA==
-----END CERTIFICATE-----`;
const BETA_KEY = `-----BEGIN PRIVATE KEY-----
MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQCyzfGqYS1jZFAQ
ncMhoEn7BgtFVP8Nh8Br/u1QgT+bpAXDdkj+ge+kH0lTiTlbr39yAXUGeiKwwptO
ol9IQmr+vb1HduZlTiLwy4Q7+/zzt0JZYPF4vmaeGxQgwZpOIC/6erFMQHdFO9kX
DtgV4KmoGXEta410gz53GrlLWnGHnb0XzadnblEULUbZD6vbz0VyETNTQl2x/3/l
wDVJ4zcxoLcZYD5Z1dC86JPlJa5yY6v6hpsoM4y3xFZyQnXSLPakawzscqvn4egM
rPeix2aRgG68ZhUikM+IqhinoWHrxu4M2g3EF6sIgYqHtxss0aBTeZiB/aQp6zZs
6Ck82L2VAgMBAAECggEADCD+CZTzH34fPpVOYSz5P71/97lwM10tShYeR9BQqIXh
PIpSTBiz0QyslxhPS1R1tHMmr/m1JIuQPe6z6xf9n99D5EG2QhJ2undPtm2dkcmx
XD9AJLTjtfS3x5C3yctoqG4jXJJglNIeY9rxAQDpo++/4TkdvL98tgHFJnhRjFr4
62rpOthkzZJvXL89xdnoyEbmQCYDrLsiJFq+1P1+1zLBCX97mtEkkFqHDYklpmQY
Dc5XJO02ROmUsBfmGtBwZzhB8PEDf5pMRC7PrBt06pX4kel81C1/K167h1n0bKZE
S72U3K1csHf3fyk7h+7vI7deDv12USLSRUPSVezgqQKBgQDYmO8F1xzw7YWxUMpn
I95k1DK0P5NQhssBqCbc8ySiqM1nAsgPKQzCk4wNc8jrInfj+hRgGaSACjPs4i49
wE33aD/cRbNbOnzPgODRNyTs/hrHvrj5NuX3/Ee/O+i5c9/BZawAQkxn0HEgUkOJ
p8ttcx0gXeKk/j0IK38Er4dqmQKBgQDTVPjELUnC0NCeDJrn+N9IP/JcmYoyjSxj
+QzdXwXNv6fRUHFHkzaNCVV+3Ka+lofNUxUTNPeB6hSX8AylDosCxHMHKMl5CbJT
QpjsBPFyaKRIHJAE+kyblL1b6BFo6/5Tq+KMPLtJGjnZdf8AAuhWKuGDhvHNA1V+
xORHOmWkXQKBgGa7QsNWYBe10K9lTlrVHGpeax4q+Ug8ZpUGmEg72qh7v9CX9SOb
qL2xFcBbpnRACPVMa9WY0/kW3cIBFUWcrF4oSAHF3Wfrub8BtaAFs7HkY/dRcpJh
g3m3YqBFXgB4ASzNeGM3Dt4+cymNWxMzTr0+2BW98f2nyHLTjo8+YdAhAoGBAJyG
uj6rgI+QFISLt4yLc+3Sl1No0chBchiWFaY9RFIxWz4Yg97MtcHeoPl2uvY9DlbQ
67IvMAeEdj5XKTZzwBiLotsxpZBF01QB5rwhqSfhQ5S5ux5EucsebuaMy6BX8ybM
D99o+BrcFu7vi7DZdnakCiZeI+iCSKe9c4siQLhtAoGAKu2j8bsPhzKB2LqriXUc
mxSB2RyTrBph1mbpLs7kKsi2km5F4po3mPUpdlNESPq2hUtx3EAnp4/xDGkwT51W
aQYDtlkFUwZbh9TtAgx4Z2xoxIHC0k0fOy5tvFsSqdBPJdJfk2A8R274H86K5k2X
TdWe8NsU5i6sKTrfR2y9iA0=
-----END PRIVATE KEY-----`;

interface Dial {
  session?: Buffer;
  maxVersion?: SecureVersion;
  minVersion?: SecureVersion;
}

function subjectOf(s: TLSSocket): string {
  const c = s.getPeerCertificate();
  return c.subject ? String(c.subject.CN) : "no certificate";
}

function dial(port: number, name: string, extra: Dial): Promise<[string, boolean, Buffer | undefined, string]> {
  return new Promise((resolve, reject) => {
    let session: Buffer | undefined = undefined;
    const s = connect({ port, host: "127.0.0.1", servername: name, rejectUnauthorized: false, ...extra }, () => {
      const got = subjectOf(s);
      const reused = s.isSessionReused();
      const proto = String(s.getProtocol());
      s.on("data", () => {});
      s.on("end", () => resolve([got, reused, session, proto]));
    });
    s.on("session", (b: Buffer) => {
      session = b;
    });
    s.on("error", reject);
  });
}

function added(): Promise<void> {
  const server = createServer({ key: ALPHA_KEY, cert: ALPHA_CERT }, (sock) => {
    sock.on("data", () => {});
    setTimeout(() => sock.end("hi"), 20);
  });
  server.addContext("beta.test", { key: BETA_KEY, cert: BETA_CERT });
  console.log("ticket keys", server.getTicketKeys().length);
  const keys = Buffer.alloc(48, 7);
  server.setTicketKeys(keys);
  console.log("ticket keys set", server.getTicketKeys().equals(keys));
  return new Promise((done) => {
    server.listen(0, "127.0.0.1", async () => {
      const port = (server.address() as { port: number }).port;
      const [a] = await dial(port, "alpha.test", {});
      console.log("alpha", a);
      const [b, , session] = await dial(port, "beta.test", {});
      console.log("beta", b, session !== undefined && session.length > 0);
      const [c, reused] = await dial(port, "beta.test", { session });
      console.log("resumed", c, reused);
      const [, , , p12] = await dial(port, "alpha.test", { maxVersion: "TLSv1.2" });
      console.log("at most 1.2", p12);
      const [, , , p13] = await dial(port, "alpha.test", { minVersion: "TLSv1.3" });
      console.log("at least 1.3", p13);
      server.close(() => done());
    });
  });
}

function chosen(): Promise<void> {
  const beta = createSecureContext({ key: BETA_KEY, cert: BETA_CERT });
  const asked: string[] = [];
  const server = createServer({
    key: ALPHA_KEY,
    cert: ALPHA_CERT,
    SNICallback: (name, cb) => {
      asked.push(name);
      setTimeout(() => cb(null, name === "beta.test" ? beta : undefined), 5);
    },
  }, (sock) => {
    sock.on("data", () => {});
    setTimeout(() => sock.end("hi"), 20);
  });
  return new Promise((done) => {
    server.listen(0, "127.0.0.1", async () => {
      const port = (server.address() as { port: number }).port;
      console.log("callback", (await dial(port, "beta.test", {}))[0]);
      console.log("callback", (await dial(port, "alpha.test", {}))[0]);
      console.log("asked", asked.join(","));
      server.close(() => done());
    });
  });
}

function pooled(): Promise<void> {
  const web = https.createServer({ key: ALPHA_KEY, cert: ALPHA_CERT }, (_req, res) => res.end("ok"));
  return new Promise((done) => {
    web.listen(0, "127.0.0.1", async () => {
      const port = (web.address() as { port: number }).port;
      const agent = new https.Agent({ rejectUnauthorized: false, maxCachedSessions: 4 });
      const get = (): Promise<boolean> =>
        new Promise((resolve, reject) => {
          https.get({ host: "127.0.0.1", port, agent, servername: "alpha.test" }, (res) => {
            const reused = (res.socket as TLSSocket).isSessionReused();
            res.on("data", () => {});
            res.on("end", () => setTimeout(() => resolve(reused), 50));
          }).on("error", reject);
        });
      console.log("agent first", await get());
      console.log("agent cached", agent._sessionCache.list.length);
      console.log("agent second", await get());
      agent.destroy();
      web.close(() => done());
    });
  });
}

function refused(): void {
  try {
    const bogus: string = "TLSv0";
    createSecureContext({ minVersion: bogus as SecureVersion });
  } catch (e) {
    console.log((e as NodeJS.ErrnoException).code, (e as Error).message);
  }
  try {
    createSecureContext({ ciphers: "no-such-cipher" });
  } catch (e) {
    console.log((e as NodeJS.ErrnoException).code);
  }
  try {
    createSecureContext({ ecdhCurve: "no-such-curve" });
  } catch (e) {
    console.log((e as Error).message);
  }
}

refused();
await added();
await chosen();
await pooled();
