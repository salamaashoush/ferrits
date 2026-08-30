// A server named inside its own listener, which is how node's documentation
// writes every example and how most node programs are written.
//
//   const server = http.createServer((req, res) => { ... server ... });
//
// This works in JavaScript because a closure captures the binding rather than
// the value: the callback runs long after the assignment. Two things had to be
// true for it to compile here. The binding's type is recorded before the
// initializer is typed, so the body sees a name that has one; and the variable
// is held in a cell rather than copied, so what the closure captured is the
// same storage the assignment writes to, and the cell is made before the
// initializer runs rather than after.
//
// The other half of this file is a listener that closes the server it is
// registered on, which frees the list being walked. A listener is allowed to
// do that and node clones its handler array so that it can.
import http from "node:http";
import net from "node:net";

const httpServer = http.createServer((req, res) => {
  // The self-reference: the server is named inside its own initializer.
  const a = httpServer.address();
  const bound = a !== null && typeof a !== "string";
  res.writeHead(200);
  res.end(req.url + " " + (bound ? "bound" : "unbound"));
});

const tcpServer = net.createServer((s) => {
  s.on("data", (c) => {
    s.write(c);
    // The same again, one closure further in.
    tcpServer.close();
  });
});

httpServer.listen(0, "127.0.0.1", () => {
  const a = httpServer.address();
  console.log("http", a !== null && typeof a !== "string" && a.port > 0);
  // Closing from inside a listener frees the list this call is walking.
  httpServer.close();
});

tcpServer.listen(0, "127.0.0.1", () => {
  const a = tcpServer.address();
  console.log("tcp", a !== null && typeof a !== "string" && a.port > 0);
  tcpServer.close();
});
