// The same program written out by hand: node has no host for a WASI 0.3
// component to hand a request to. `main.ts` beside this hosts the
// component through this compiler's reader, and `just conformance` holds
// the two to the same output.
console.log(201, "text/plain", "POST");
console.log("POST /hello?x=1 body=ping echo=back");
console.log(201, "GET");
console.log("GET / body=");
console.log(200, "proxy");
console.log("upstream said 200 hello from /upstream");
