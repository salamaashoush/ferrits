// engine-lacks: wasi reverse lookup, `wasi:sockets` resolving a name to addresses and never an address to a name
// bun-diverges: bun answers `undefined` where node answers the port's own
// digits for a service with no name, and its two argument errors are worded
// differently; its inspector also breaks a two-field object across lines that
// node keeps on one. node is the contract.
// `dns.lookupService`, which is `getnameinfo` and is the inverse of `lookup`
// rather than another spelling of it: an address and a port back to a host
// name and a service name.
//
// Everything here reads the platform's own tables, `/etc/hosts` and
// `/etc/services`, so the answers are the machine's. That is the point: every
// engine on this machine reads the same two files, and what is being checked
// is that they agree about what those files say.
//
// The address is parsed rather than resolved, which is node's rule too, so a
// name is an argument error and not a second lookup.
import { lookupService } from "node:dns/promises";

console.log(await lookupService("127.0.0.1", 80));
console.log(await lookupService("127.0.0.1", 22));
console.log(await lookupService("127.0.0.1", 0));
console.log(await lookupService("::1", 443));

// The port is checked before anything is asked of the platform, and the
// address before any name lookup could happen.
const bad: [string, number][] = [
  ["not-an-ip", 80],
  ["localhost", 80],
  ["127.0.0.1", -1],
  ["127.0.0.1", 65536],
];
for (const [address, port] of bad) {
  try {
    await lookupService(address, port);
  } catch (e) {
    console.log("threw:", (e as Error).message);
  }
}
export {};
