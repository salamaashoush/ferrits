// irreconcilable
// The resolver's server list, and the one place here where the two engines do
// not agree with each other, so there is no answer that matches both.
//
// `node:dns`'s own `setServers` persists and bun's does too, in both modules.
// Node's `node:dns/promises` `setServers` validates its argument and throws on
// a bad one, and then does not change what its own `getServers` reports: the
// resolver it sets and the one it reads back are not the same object there.
// This follows bun and `node:dns`, because a setter whose getter cannot see it
// is not a behaviour worth reproducing.
//
// Everything else below is what all three agree on, and none of it needs a
// network, which is what makes it worth pinning at all.
//
// Every line here is a spelling node accepts or refuses, and the two are not
// symmetric with what it prints back. A port of 53 is written as no port at
// all, and a port beside a v6 address is bracketed, because every other
// reading of the last colon is ambiguous: `::1:53` is an address, not `::1` on
// port 53. So the pair round-trips only if both halves agree about all four
// forms, which is what this checks.
//
// An address the resolver cannot read is a throw rather than a server quietly
// missing from the list, and the whole list is read before any of it is kept:
// a bad entry in the middle leaves the resolver as it was.
import { getServers, setServers } from "node:dns/promises";

function set(label: string, list: string[]): void {
  try {
    setServers(list);
    console.log(label + " -> " + JSON.stringify(getServers()));
  } catch (e) {
    console.log(label + " throws " + (e as Error).message);
  }
}

set("empty       ", []);
set("v4          ", ["1.1.1.1"]);
set("two         ", ["1.1.1.1", "8.8.8.8"]);
set("v6          ", ["2001:4860:4860::8888"]);
set("v6 with port", ["[2001:4860:4860::8888]:5353"]);
set("v4 with port", ["8.8.8.8:5353"]);
set("port 53     ", ["8.8.8.8:53"]);
set("loopback    ", ["127.0.0.1"]);
// Refused, and the list is unchanged afterwards.
set("not an ip   ", ["nope"]);
set("empty string", [""]);
// Port zero is what a caller writes for "the default", which both engines
// read as 53 rather than as an address they cannot use.
set("port zero   ", ["8.8.8.8:0"]);
set("half bad    ", ["1.1.1.1", "nope"]);
console.log("after refusals -> " + JSON.stringify(getServers()));
