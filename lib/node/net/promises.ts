// `node:net/promises` overlay: re-exports `connect` and `listen` from the
// native `ferrits:internal/net/promises` table plus `BlockList`,
// `SocketAddress`, `isIP`, `isIPv4`, and `isIPv6` from `node:net`.

export * from "ferrits:internal/net/promises";
export { BlockList, SocketAddress, isIP, isIPv4, isIPv6 } from "../net.ts";
