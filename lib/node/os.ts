// `node:os` overlay: exposes `os.networkInterfaces()` with Node's exact
// IPv4 / IPv6 discriminated shapes (no `scopeid` property on IPv4 entries)
// and Node 27's `os.guessFileDescriptorType(fd)`.

import * as binding from "ferrits:internal/os";
import * as fsBinding from "ferrits:internal/fs";
import * as tty from "node:tty";
import { NodeRangeError } from "./internal/errors.ts";

export * from "ferrits:internal/os";

export interface NetworkInterfaceInfoIPv4 {
  address: string;
  netmask: string;
  family: "IPv4";
  mac: string;
  internal: boolean;
  cidr: string | null;
}

export interface NetworkInterfaceInfoIPv6 {
  address: string;
  netmask: string;
  family: "IPv6";
  mac: string;
  internal: boolean;
  cidr: string | null;
  scopeid: number;
}

export type NetworkInterfaceInfo = NetworkInterfaceInfoIPv4 | NetworkInterfaceInfoIPv6;

export function networkInterfaces(): Record<string, NetworkInterfaceInfo[]> {
  const raw = binding._networkInterfaces();
  const out: Record<string, NetworkInterfaceInfo[]> = {};
  for (let i = 0; i < raw.length; i++) {
    const r = raw[i]!;
    let list = out[r.name];
    if (!list) {
      list = [];
      out[r.name] = list;
    }
    if (r.family === "IPv6") {
      const info: NetworkInterfaceInfoIPv6 = {
        address: r.address,
        netmask: r.netmask,
        family: "IPv6",
        mac: r.mac,
        internal: r.internal,
        cidr: r.cidr,
        scopeid: r.scopeid,
      };
      list.push(info);
    } else {
      const info: NetworkInterfaceInfoIPv4 = {
        address: r.address,
        netmask: r.netmask,
        family: "IPv4",
        mac: r.mac,
        internal: r.internal,
        cidr: r.cidr,
      };
      list.push(info);
    }
  }
  return out;
}

export type FileDescriptorType = "TTY" | "FILE" | "PIPE" | "TCP" | "UDP" | "UNKNOWN";

export function guessFileDescriptorType(fd: number): FileDescriptorType {
  if (typeof fd !== "number" || !Number.isInteger(fd) || fd < 0) {
    throw new NodeRangeError("ERR_INVALID_FD", `"fd" must be a positive integer: ${String(fd)}`);
  }
  if (tty.isatty(fd)) return "TTY";
  try {
    const st = fsBinding.fstatSync(fd);
    if (st.isFile() || st.isCharacterDevice() || st.isBlockDevice()) return "FILE";
    if (st.isFIFO()) return "PIPE";
    if (st.isSocket()) return "TCP";
    return "UNKNOWN";
  } catch {
    return "UNKNOWN";
  }
}
