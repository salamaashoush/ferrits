// `net.isIP` and its two halves, which are the whole of node's address
// grammar and open no socket.
//
// Every line here is one where the platform's own parser and node's disagree,
// which is why this is written out rather than handed to `inet_pton`. A
// leading zero is not an octet with a zero in front of it: some libcs accept
// `01.1.1.1` and others read `0177.0.0.1` as octal, and node answers 0 for
// both. A zone suffix is the other end of it, `fe80::1%eth0` being an address
// node recognises and no libc does.
//
// The rest is RFC 4291's shape, which node's alternation enumerates: at most
// one `::`, eight sixteen-bit groups counting a trailing dotted quad as the
// two it stands for, and eight exactly where there is no `::` at all. So
// seven groups on their own are not an address and neither are nine, `1:2:`
// is not `1:2::`, and `1:2:3:4:5:6:7:8::` has one group too many.
import { isIP, isIPv4, isIPv6 } from "node:net";

const cases: string[] = [
  // The dotted quad, and the six ways of not being one.
  "127.0.0.1", "0.0.0.0", "255.255.255.255",
  "01.1.1.1", "0177.0.0.1", "00.1.1.1", "10.010.1.1",
  "256.1.1.1", "1.2.3", "1.2.3.4.5", "1.2.3.", "-1.2.3.4",
  // Surrounding space is not trimmed, and the empty string is not an address.
  "", " 1.2.3.4", "1.2.3.4 ",
  // The hexadecimal form, compressed and not.
  "::", "::1", "1::", "1::8", "1:2:3:4:5:6:7:8",
  "abcd:ef01:2345:6789:abcd:ef01:2345:6789", "ABCD::EF01",
  // The count, which is what `::` makes decidable and two of them do not.
  "1:2:3:4:5:6:7", "1:2:3:4:5:6:7:8:9", "1:2:3:4:5:6:7:8::",
  "1:2:3:4:5:6:7::", "1:::2", ":1:2:3:4:5:6:7", "1:2:", "12345::",
  // The dotted quad in the last thirty-two bits, which counts as two groups
  // and may only be last.
  "::ffff:1.2.3.4", "1:2:3:4:5:6:1.2.3.4", "::1.2.3.4",
  "::ffff:1.2.3.4.5", "1.2.3.4::",
  // The zone, which belongs to this form and to no other.
  "fe80::1%eth0", "::1%lo0", "::1%", "%eth0", "fe80::1%eth 0",
  // Not hexadecimal.
  "g::1", "::g",
];

for (const c of cases) {
  console.log(JSON.stringify(c) + " " + isIP(c) + " " + isIPv4(c) + " " + isIPv6(c));
}
