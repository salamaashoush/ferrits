import * as net from "node:net";

const bl = new net.BlockList();
console.log("isBlockList:", net.BlockList.isBlockList(bl), net.BlockList.isBlockList({}));

bl.addAddress("123.123.123.123");
bl.addRange("10.0.0.1", "10.0.0.10");
bl.addSubnet("8592:757c:efae:4e45::", 64, "ipv6");

console.log("size:", bl.size);
console.log(
  "checks:",
  bl.check("123.123.123.123"),
  bl.check("10.0.0.3"),
  bl.check("10.0.0.11"),
  bl.check("222.111.111.222"),
  bl.check("::ffff:123.123.123.123", "ipv6"),
  bl.check("8592:757c:efae:4e45::1", "ipv6"),
  bl.check("8592:757c:efae:4e46::1", "ipv6"),
);

// SocketAddress integration
const sa = new net.SocketAddress({ address: "10.0.0.5" });
console.log("sa:", bl.check(sa));

// CIDR + remove + JSON roundtrip
bl.addCIDR("192.168.1.0/24");
console.log("cidr:", bl.check("192.168.1.42"), bl.check("192.168.2.1"));
bl.removeAddress("123.123.123.123");
console.log("afterRemove:", bl.check("123.123.123.123"), bl.size);

const saved = bl.toJSON();
const bl2 = new net.BlockList();
bl2.fromJSON(saved);
console.log("roundtrip:", bl2.size === bl.size, bl2.check("10.0.0.5"), bl2.check("192.168.1.42"));

bl2.clear();
console.log("cleared:", bl2.size, bl2.check("10.0.0.5"));
console.log("private:", net.BlockList.PRIVATE_RANGES.length);
