import * as dns from "node:dns";
import * as dnsPromises from "node:dns/promises";
import * as http from "node:http";
import * as tls from "node:tls";

// 1. DNS constants, default result order, Resolver, callback lookupService
console.log("dns codes:", dns.NODATA, dns.NOTFOUND, dns.TIMEOUT, dns.CANCELLED, dns.EOF);
console.log("dns/p codes:", dnsPromises.NODATA, dnsPromises.SERVFAIL, dnsPromises.REFUSED);
console.log("order0:", dns.getDefaultResultOrder());
dns.setDefaultResultOrder("ipv4first");
console.log("order1:", dns.getDefaultResultOrder(), dnsPromises.getDefaultResultOrder());
dns.setDefaultResultOrder("verbatim");

const r = new dns.Resolver();
const rp = new dnsPromises.Resolver();
console.log("servers:", Array.isArray(r.getServers()), Array.isArray(rp.getServers()));

await new Promise<void>((resolve, reject) => {
  dns.lookupService("127.0.0.1", 80, (err, host, svc) => {
    if (err) reject(err);
    else {
      console.log("lookupService:", typeof host === "string" && host.length > 0, typeof svc === "string" && svc.length > 0);
      resolve();
    }
  });
});

// 2. TLS CA certificates API
const sysCerts = tls.getCACertificates("system");
console.log("tls ca:", Array.isArray(sysCerts), Array.isArray(tls.getCACertificates("default")));
if (sysCerts.length > 0) {
  tls.setDefaultCACertificates([sysCerts[0]!]);
  const d1 = tls.getCACertificates("default");
  console.log("tls ca override:", d1.length, d1[0] === sysCerts[0]);
}

// 3. HTTP IncomingMessage.signal
const server = http.createServer((req, res) => {
  const sig = req.signal;
  console.log("req signal:", typeof sig === "object" && sig !== null, sig.aborted);
  res.end("ok");
});
await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", () => resolve()));
const addr = server.address() as { port: number };
const body = await new Promise<string>((resolve, reject) => {
  http.get(`http://127.0.0.1:${addr.port}/ping`, (res) => {
    let data = "";
    res.on("data", (c) => { data += String(c); });
    res.on("end", () => resolve(data));
  }).on("error", reject);
});
console.log("http body:", body);
await new Promise<void>((resolve) => server.close(() => resolve()));
