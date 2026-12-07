// Wave 12 Node.js networking parity conformance test:
// `node:url` legacy & WHATWG helpers (`Url`, `parse`, `format`, `resolve`,
// `resolveObject`, `urlToHttpOptions`, `fileURLToPathBuffer`, `domainToASCII`,
// `domainToUnicode`, `URLPattern`), `node:net.BoundSocket`, and
// `node:http.setGlobalProxyFromEnv`.

import * as url from "node:url";
import * as net from "node:net";
import * as http from "node:http";

// 1. domainToASCII / domainToUnicode
console.log("ascii-es", url.domainToASCII("español.com"));
console.log("ascii-zh", url.domainToASCII("中文.com"));
console.log("ascii-bad", JSON.stringify(url.domainToASCII("xn--iñvalid")));
console.log("uni-es", url.domainToUnicode("xn--espaol-zwa.com"));
console.log("uni-zh", url.domainToUnicode("xn--fiq228c.com"));

// 2. urlToHttpOptions
const opts = url.urlToHttpOptions(new URL("https://user:pass@[::1]:8443/a/b?x=1#h"));
console.log("httpOpts", opts.protocol, opts.hostname, opts.port, opts.pathname, opts.search, opts.path, opts.hash, opts.auth);

// 3. fileURLToPathBuffer
const pathBuf = url.fileURLToPathBuffer("file:///tmp/demo.txt");
console.log("pathBuf", Buffer.isBuffer(pathBuf), pathBuf.toString("utf8"));

// 4. Legacy url.parse / url.format / Url
const parsed = url.parse("http://user:pass@host.com:8080/p/a/t/h?query=string#hash", true);
const q = parsed.query as Record<string, string>;
console.log("parsed", parsed.protocol, parsed.slashes, parsed.auth, parsed.host, parsed.port, parsed.hostname, parsed.pathname, parsed.search, q["query"], parsed.hash);
console.log("formatted-parsed", url.format(parsed));
console.log("formatted-obj", url.format({ protocol: "https", hostname: "example.com", port: 443, pathname: "/api", query: { a: "1", b: "2" }, hash: "#top" }));
console.log("formatted-url", url.format(new URL("https://a:b@xn--espaol-zwa.com/p?q=1#h"), { auth: false, fragment: false, search: false, unicode: true }));

// 5. url.resolve / url.resolveObject
console.log("res1", url.resolve("/one/two/three", "four"));
console.log("res2", url.resolve("http://example.com/", "/one"));
console.log("res3", url.resolve("http://example.com/one", "/two"));
console.log("res4", url.resolve("http://example.com/a/b/c", "../d"));
const resObj = url.resolveObject("http://example.com/a/b", "./c?k=v#h");
console.log("resObj", resObj.href, resObj.pathname, resObj.search, resObj.hash);

// 6. URLPattern re-exported from node:url
const pat = new url.URLPattern({ pathname: "/rooms/:id" });
const m = pat.exec("https://game.example/rooms/42");
console.log("url-pattern", pat.test("https://game.example/rooms/42"), m?.pathname.groups["id"]);

// 7. node:net.BoundSocket & node:http.setGlobalProxyFromEnv
console.log("BoundSocket-fn", typeof net.BoundSocket);
const cleanup = http.setGlobalProxyFromEnv();
console.log("proxy-cleanup", typeof cleanup);
cleanup();
console.log("networking_parity_12: ok");
