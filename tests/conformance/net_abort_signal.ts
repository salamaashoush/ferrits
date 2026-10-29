// A server listening under a signal closes when it aborts, and a socket
// connecting under one is destroyed with node's `AbortError`, whether the
// signal had aborted before the call or aborts while the connect is out.
// node's `connect` undoes the first destroy and connects that socket anyway,
// and it is heard connecting before the second socket's close, a close
// callback being the last phase of the loop's turn.
import net from "node:net";

const order: string[] = [];
const ac = new AbortController();
// What the aborted connect may already have reached is let go of, so the
// server's close is not waiting on it.
const server = net.createServer((socket) => socket.destroy());
server.on("close", () => order.push("server close"));
server.listen({ port: 0, host: "127.0.0.1", signal: ac.signal }, () => {
  const port = (server.address() as net.AddressInfo).port;
  order.push(`listening ${server.listening}`);

  const early = new AbortController();
  early.abort();
  const before = net.connect({ port, host: "127.0.0.1", signal: early.signal });
  before.on("error", (e: NodeJS.ErrnoException) => order.push(`before ${e.name} ${e.code}`));
  before.on("connect", () => order.push("before connect"));
  // No handle was ever opened, so node's `close` carries no `hadError`.
  before.on("close", (hadError?: boolean) => order.push(`before close ${hadError}`));

  const late = new AbortController();
  const during = net.connect({ port, host: "127.0.0.1", signal: late.signal });
  during.on("error", (e: NodeJS.ErrnoException) => order.push(`during ${e.name} ${e.code}`));
  during.on("close", (hadError: boolean) => {
    order.push(`during close ${hadError} ${during.destroyed}`);
    ac.abort();
    order.push(`aborted ${server.listening}`);
  });
  late.abort();
});

process.on("exit", () => console.log(order.join("\n")));
