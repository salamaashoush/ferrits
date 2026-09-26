// A builtin's properties destructured where it is made read the way `o.name`
// reads them, and a channel's ends destructured out of `new MessageChannel()`
// check against the listener annotations on either end, as `ch.port1` does.

const { port1, port2 } = new MessageChannel();
port2.on("message", (m: string) => {
  console.log("got", m);
  port1.close();
  port2.close();
});
port1.postMessage("hi");
const { host, pathname, searchParams } = new URL("https://example.com/a/b?c=1");
console.log(host, pathname, searchParams.get("c"));
const { size } = new Map([[1, 2], [3, 4]]);
console.log(size);
