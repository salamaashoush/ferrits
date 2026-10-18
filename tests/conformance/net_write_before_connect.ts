// What a client writes and ends before its connect has finished is held until
// it has, then sent in order with the FIN after it. `write` answers whether
// what is held is under the high-water mark, as it does once connected.
import net from "node:net";

const server = net.createServer((c) => {
  let got = "";
  c.on("data", (d) => {
    got += d.toString();
  });
  c.on("end", () => {
    console.log("server got", JSON.stringify(got));
    c.end();
    server.close();
  });
});

server.listen(0, "127.0.0.1", () => {
  const port = (server.address() as net.AddressInfo).port;
  const s = net.connect(port, "127.0.0.1");
  s.on("connect", () => console.log("connect"));
  s.on("close", () => console.log("client close"));
  console.log("write", s.write("one "), s.write("two"));
  s.end();
});
