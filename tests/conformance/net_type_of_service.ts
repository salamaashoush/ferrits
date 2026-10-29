// engine-lacks: wasi the IP type-of-service option, which `wasi:sockets` has no setter for and answers ENOPROTOOPT
// `setTypeOfService` and `getTypeOfService`: the IPv4 TOS byte or the IPv6
// traffic class on the socket's own family, held until a socket that has no
// descriptor yet connects, and refused past a byte.
import * as net from "node:net";

const idle = new net.Socket();
console.log("no handle", idle.getTypeOfService(), idle.setTypeOfService(8) === idle, idle.getTypeOfService());

async function family(host: string): Promise<void> {
  const server = net.createServer((c) => c.end());
  await new Promise<void>((done) => server.listen(0, host, () => done()));
  const port = (server.address() as net.AddressInfo).port;
  await new Promise<void>((done) => {
    const c = net.connect({ port, host, typeOfService: 4 }, () => {
      console.log(host, "on connect", c.getTypeOfService());
      c.setTypeOfService(0x20);
      console.log(host, "after", c.getTypeOfService());
      try {
        c.setTypeOfService(300);
      } catch (e) {
        const err = e as NodeJS.ErrnoException;
        console.log(err.code, err.message);
      }
      c.destroy();
      server.close(() => done());
    });
  });
}

await family("127.0.0.1");
await family("::1");
