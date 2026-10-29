// `node:net`'s socket and server options, each against node:
// `allowHalfOpen` keeping the writable side past the peer's end,
// `pauseOnConnect` holding a connection's bytes until it is resumed,
// `maxConnections` with `drop`, and `unref` letting the process go with a
// server still listening.
import * as net from "node:net";

function listen(server: net.Server, arg: number | string): Promise<void> {
  return new Promise<void>((done) => {
    if (typeof arg === "number") server.listen(arg, "127.0.0.1", () => done());
    else server.listen(arg, () => done());
  });
}

function closed(server: net.Server): Promise<void> {
  return new Promise<void>((done) => server.close(() => done()));
}

function portOf(server: net.Server): number {
  return (server.address() as net.AddressInfo).port;
}

// `allowHalfOpen`: the server reads the client's end and still answers.
{
  const server = net.createServer({ allowHalfOpen: true }, (c) => {
    let text = "";
    c.on("data", (d: Buffer) => (text += d.toString()));
    c.on("end", () => {
      console.log("half open, still writable", c.writable);
      c.end("after end: " + text);
    });
  });
  await listen(server, 0);
  const got = await new Promise<string>((done) => {
    let text = "";
    const c = net.connect(portOf(server), "127.0.0.1", () => c.end("question"));
    c.on("data", (d: Buffer) => (text += d.toString()));
    c.on("close", () => done(text));
  });
  console.log("answer", got);
  await closed(server);
}

// `pauseOnConnect`: nothing is read until the connection is resumed.
{
  const server = net.createServer({ pauseOnConnect: true }, (c) => {
    let got = "";
    c.on("data", (d: Buffer) => (got += d.toString()));
    setTimeout(() => {
      console.log("paused, read so far", JSON.stringify(got), c.isPaused());
      c.on("end", () => {
        console.log("resumed, read", JSON.stringify(got));
        c.end();
      });
      c.resume();
    }, 50);
  });
  await listen(server, 0);
  await new Promise<void>((done) => {
    const c = net.connect(portOf(server), "127.0.0.1", () => c.end("held"));
    c.on("close", () => done());
  });
  await closed(server);
}

// `maxConnections`: the one past it is dropped, and `drop` says where from.
{
  const server = net.createServer((c) => c.on("end", () => c.end()));
  server.maxConnections = 1;
  server.on("drop", (data) => console.log("drop", data?.localAddress, typeof data?.remotePort));
  await listen(server, 0);
  const port = portOf(server);
  const first = net.connect(port, "127.0.0.1");
  await new Promise<void>((done) => first.on("connect", () => done()));
  await new Promise<void>((done) => setTimeout(done, 20));
  const second = net.connect(port, "127.0.0.1");
  await new Promise<void>((done) => second.on("close", () => done()));
  console.log("second closed");
  first.end();
  await new Promise<void>((done) => first.on("close", () => done()));
  await closed(server);
}

// `unref`: a listening server that is unref'd does not keep the process up.
const idle = net.createServer(() => {});
idle.listen(0, "127.0.0.1", () => {
  console.log("idle listening, unref'd");
  idle.unref();
});
process.on("exit", () => console.log("exited with the server still listening", idle.listening));
