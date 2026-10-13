// `dns.lookup`, which is `getaddrinfo` handed a callback, and the options it
// and `dns/promises`' `lookup` both read: `family`, `hints`, `all`, `order`
// and `verbatim`.
//
// A host that is already an address is answered as it was written and with no
// resolver asked, which is what most of this stands on: nothing here reaches
// the network, and the one name is `localhost`, asked for in a family so that
// which addresses a machine gives it does not show.
//
// The callback is handed `(err, address, family)`, or `(err, addresses)`
// where `all` was written `true`, and never inside the call that registered
// it. For an address that is `process.nextTick`, so it runs ahead of a promise
// reaction queued before it and in order with the ticks either side.
import * as dns from "node:dns";
import { lookup } from "node:dns/promises";
import { isIP } from "node:net";

const show =
  (label: string) =>
  (err: NodeJS.ErrnoException | null, address: string, family: number): void => {
    console.log(label, err, address, family);
  };

dns.lookup("127.0.0.1", show("v4:"));
dns.lookup("::1", show("v6:"));
// An address is not resolved, so the family asked for is not applied to it
// and the text is not rewritten.
dns.lookup("127.0.0.1", 6, show("family 6, of a v4 address:"));
dns.lookup("::0001", { family: 4 }, show("as written:"));
dns.lookup("::ffff:1.2.3.4", { family: "IPv6", hints: dns.V4MAPPED | dns.ALL }, show("mapped:"));
dns.lookup("::1", { all: false, order: "ipv4first", verbatim: true }, show("one:"));
dns.lookup("127.0.0.1", { all: true }, (err, addresses) => {
  console.log("all:", err, addresses);
});
console.log("no callback has run yet");

// The shape a program wrapping the callback form in a promise writes.
function resolveAll(host: string): Promise<dns.LookupAddress[]> {
  return new Promise((resolve, reject) => {
    dns.lookup(host, { all: true, hints: dns.ADDRCONFIG }, (error, list) => {
      if (!error) resolve(list);
      else reject(error);
    });
  });
}

const local = await resolveAll("localhost");
console.log(
  "localhost:",
  local.length > 0,
  local.every((entry) => isIP(entry.address) === entry.family),
);

const four = await new Promise<string>((resolve, reject) => {
  dns.lookup("localhost", 4, (err, address, family) => {
    if (err) reject(err);
    else resolve(`${address} ${family}`);
  });
});
console.log("localhost, family 4:", four);

const fours = await new Promise<dns.LookupAddress[]>((resolve, reject) => {
  dns.lookup("localhost", { family: 4, all: true, order: "ipv6first" }, (err, addresses) => {
    if (err) reject(err);
    else resolve(addresses);
  });
});
console.log("localhost, every one of family 4:", fours.length > 0, fours.every((a) => a.family === 4));

console.log(await lookup("127.0.0.1"));
console.log(await lookup("::1", 4));
console.log(await lookup("::1", { all: true }));
console.log(await lookup("localhost", { family: 4, verbatim: false }));

// Where the callback lands among what else was queued. Inside a timer rather
// than at the top level, where node drains a module's own promise reactions
// ahead of its ticks.
await new Promise<void>((done) => {
  setTimeout(() => {
    const order: string[] = [];
    void Promise.resolve().then(() => order.push("promise"));
    process.nextTick(() => order.push("tick before"));
    dns.lookup("127.0.0.1", () => {
      order.push("lookup");
      process.nextTick(() => order.push("tick inside"));
      void Promise.resolve().then(() => order.push("promise inside"));
    });
    dns.lookup("::1", { all: true }, () => order.push("lookup all"));
    process.nextTick(() => order.push("tick after"));
    void lookup("127.0.0.1").then(() => order.push("promise lookup"));
    order.push("sync");
    setTimeout(() => {
      console.log(order.join(", "));
      done();
    }, 10);
  }, 0);
});

// What node refuses, it refuses at the call and in both forms: a family that
// is not 0, 4 or 6, and hints that are not made of the three flags. An empty
// host name is thrown by the callback form and rejected by the promise one.
const ignore = (): void => {};
function refused(label: string, call: () => void): void {
  try {
    call();
    console.log(label, "ran");
  } catch (e) {
    console.log(label, (e as Error).name, "/", (e as Error).message);
  }
}
refused("family 5:", () => dns.lookup("localhost", 5, ignore));
refused("family 4.5, as an option:", () => dns.lookup("localhost", { family: 4.5 }, ignore));
refused("hints 1:", () => dns.lookup("localhost", { hints: 1 }, ignore));
refused("hints -1:", () => dns.lookup("localhost", { all: true, hints: -1 }, ignore));
refused("hints before family:", () => dns.lookup("localhost", { family: 5, hints: 1 }, ignore));
refused("no host:", () => dns.lookup("", ignore));
refused("a zero byte:", () => dns.lookup("local\0host", ignore));
refused("family 5, promised:", () => void lookup("localhost", 5));
refused("hints 1, promised:", () => void lookup("localhost", { hints: 1 }));
refused("hints with a fraction:", () => dns.lookup("127.0.0.1", { hints: dns.ALL + 0.9 }, ignore));
try {
  await lookup("");
} catch (e) {
  console.log("no host, promised:", (e as Error).name, "/", (e as Error).message);
}

// The flags are the platform's own numbers, so what is printed is what holds
// of them on every one: three different bits.
const flags = [dns.ADDRCONFIG, dns.V4MAPPED, dns.ALL];
console.log(
  "flags:",
  flags.every((f) => f > 0 && (f & (f - 1)) === 0),
  new Set(flags).size,
);
