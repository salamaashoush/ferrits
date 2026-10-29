// `autoSelectFamily` over a name with an address in each family: the server
// is on IPv4 alone, so the IPv6 attempt is refused and the next one connects,
// and the socket says which it tried. With nothing listening every attempt is
// refused, which is one `AggregateError` carrying the first error's code.
import net from "node:net";
import { lookup } from "node:dns/promises";

const families = (await lookup("localhost", { all: true })).map((a) => a.family).join(",");
const withoutPort = (list: string[]) => list.map((a) => a.slice(0, a.lastIndexOf(":")));

const server = net.createServer((socket) => socket.end());
server.listen(0, "127.0.0.1", () => {
  const port = (server.address() as net.AddressInfo).port;
  const client = net.connect({ port, host: "localhost", autoSelectFamily: true });
  client.on("connect", () => {
    console.log("families", families);
    console.log("tried", JSON.stringify(withoutPort(client.autoSelectFamilyAttemptedAddresses)));
    console.log("connected", client.remoteAddress, client.remoteFamily);
  });
  client.on("close", () => {
    server.close(() => {
      const refused = net.connect({ port, host: "localhost", autoSelectFamily: true });
      refused.on("error", (e: NodeJS.ErrnoException) => {
        const errors = e instanceof AggregateError ? e.errors.length : 0;
        console.log("refused", e.name, e.code, errors);
        console.log("tried", JSON.stringify(withoutPort(refused.autoSelectFamilyAttemptedAddresses)));
      });
    });
  });
  client.resume();
});
