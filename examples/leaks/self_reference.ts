// A server named inside its own initializer, made and closed every turn.
//
//   ./target/release/tsllvm build --stats examples/leaks/self_reference.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes. What this
// measures is the shape node's own documentation is written in and what it
// costs here: the binding is a cell rather than a copy, because a closure
// captures the binding and the value is not there yet, and the cell is one
// more counted allocation per server that has to come back.
//
// It is also the cycle, twice over. The listener captures the socket it is
// registered on and the server it was made by, and both go when each reaches
// its terminal state rather than when a count falls.
import net from "node:net";
const TURNS = Number(process.argv[2] ?? "200");
let made = 0;
function round(): void {
  // A server named inside its own initializer, so the binding is a cell and
  // the closure captured it rather than a copy. The cycle is the same one
  // every listener that captures its own emitter makes.
  const server = net.createServer((s) => {
    s.on("data", () => { s.end(); server.close(); });
  });
  server.listen(0, "127.0.0.1", () => {
    const a = server.address();
    const port = a !== null && typeof a !== "string" ? a.port : 0;
    const c = net.connect(port, "127.0.0.1");
    c.on("connect", () => { c.write(new Uint8Array(1)); });
    c.on("close", () => {
      made++;
      if (made >= TURNS) { console.log(made > 0); return; }
      round();
    });
  });
}
round();
