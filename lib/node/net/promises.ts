// `node:net/promises` overlay: re-exports `connect` and `listen` from the
// native `ferrits:internal/net/promises` table, `isIP`/`isIPv4`/`isIPv6`
// directly from `ferrits:internal/net`, plus `BlockList` and `SocketAddress`
// from `node:net`.

export * from "ferrits:internal/net/promises";
export { isIP, isIPv4, isIPv6 } from "ferrits:internal/net";
export { BlockList, SocketAddress } from "../net.ts";
