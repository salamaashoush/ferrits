// `node:net`'s address tests read through the namespace, by name and as
// values: the module re-exports the table's three, and a re-export of a
// builtin's member is that member wherever it is reached.
import * as net from "node:net";
import { isIP } from "node:net";

console.log(net.isIP("1.2.3.4"), isIP("::1"), net.isIP("nope"), typeof net.isIP);
const v4 = net.isIPv4;
const v6 = net.isIPv6;
console.log(v4("1.2.3.4"), v4("::1"), v6("::1"), v6("1.2.3.4"));
