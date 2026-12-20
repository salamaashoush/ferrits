// W3C Web Serial API (`navigator.serial`, `Serial`, `SerialPort`) over POSIX
// termios primitives in `runtime/hardware.c`.

import * as raw from "ferrits:hardware/raw";

export type ParityType = "none" | "even" | "odd";
export type FlowControlType = "none" | "hardware";

export interface SerialPortFilter {
  usbVendorId?: number;
  usbProductId?: number;
}

export interface SerialPortRequestOptions {
  filters?: SerialPortFilter[];
}

export interface SerialOptions {
  baudRate: number;
  dataBits?: number;
  stopBits?: number;
  parity?: ParityType;
  bufferSize?: number;
  flowControl?: FlowControlType;
}

export interface SerialPortInfo {
  usbVendorId?: number;
  usbProductId?: number;
  path?: string;
}

export interface SerialOutputSignals {
  dataTerminalReady?: boolean;
  requestToSend?: boolean;
  break?: boolean;
}

export interface SerialInputSignals {
  dataCarrierDetect: boolean;
  clearToSend: boolean;
  ringIndicator: boolean;
  dataSetReady: boolean;
}

export class SerialPort extends EventTarget {
  private readonly _path: string;
  private readonly _info: SerialPortInfo;
  private _handle: MediaValue | null = null;
  private _readable: ReadableStream<Uint8Array> | null = null;
  private _writable: WritableStream<Uint8Array> | null = null;
  private _readTimer: ReturnType<typeof setInterval> | null = null;

  onconnect: ((ev: Event) => void) | null = null;
  ondisconnect: ((ev: Event) => void) | null = null;

  constructor(path: string, info: SerialPortInfo = {}, existingHandle: MediaValue | null = null) {
    super();
    this._path = path;
    this._info = { ...info, path };
    this._handle = existingHandle;
  }

  get connected(): boolean { return this._handle !== null; }
  get readable(): ReadableStream<Uint8Array> | null { return this._readable; }
  get writable(): WritableStream<Uint8Array> | null { return this._writable; }

  getInfo(): SerialPortInfo {
    return { ...this._info };
  }

  async open(options: SerialOptions): Promise<void> {
    if (this._readable !== null || this._writable !== null) {
      throw new DOMException("The port is already open.", "InvalidStateError");
    }
    const baud = options.baudRate;
    if (!(Number.isFinite(baud) && baud > 0)) {
      throw new TypeError("SerialOptions.baudRate must be a positive number");
    }
    const dataBits = options.dataBits ?? 8;
    if (dataBits !== 7 && dataBits !== 8) {
      throw new TypeError("SerialOptions.dataBits must be 7 or 8");
    }
    const stopBits = options.stopBits ?? 1;
    if (stopBits !== 1 && stopBits !== 2) {
      throw new TypeError("SerialOptions.stopBits must be 1 or 2");
    }
    const parity = options.parity ?? "none";
    const parityCode = parity === "even" ? 1 : (parity === "odd" ? 2 : 0);
    const flowCode = options.flowControl === "hardware" ? 1 : 0;
    const bufSize = Math.max(64, Math.min(16 * 1024 * 1024, Math.floor(options.bufferSize ?? 4096)));

    if (this._handle === null) {
      const h = raw.serialOpen(this._path, baud, dataBits, stopBits, parityCode, flowCode);
      if (h === null) {
        throw new DOMException(`Failed to open serial port '${this._path}'`, "NetworkError");
      }
      this._handle = h;
    }

    const handle = this._handle;
    const scratch = new Uint8Array(bufSize);

    this._readable = new ReadableStream<Uint8Array>({
      start: (controller) => {
        this._readTimer = setInterval(() => {
          if (this._handle === null) {
            if (this._readTimer !== null) {
              clearInterval(this._readTimer);
              this._readTimer = null;
            }
            return;
          }
          const n = raw.serialRead(handle, scratch);
          if (n > 0) {
            controller.enqueue(scratch.slice(0, n));
          } else if (n < 0) {
            if (this._readTimer !== null) {
              clearInterval(this._readTimer);
              this._readTimer = null;
            }
            try { controller.close(); } catch {}
          }
        }, 5);
      },
      cancel: () => {
        if (this._readTimer !== null) {
          clearInterval(this._readTimer);
          this._readTimer = null;
        }
      },
    });

    this._writable = new WritableStream<Uint8Array>({
      write: (chunk) => {
        if (this._handle === null) {
          throw new DOMException("The serial port is closed.", "InvalidStateError");
        }
        let offset = 0;
        while (offset < chunk.byteLength) {
          const slice = offset === 0 ? chunk : chunk.subarray(offset);
          const written = raw.serialWrite(handle, slice);
          if (written < 0) {
            throw new DOMException("Serial port write failed.", "NetworkError");
          }
          if (written === 0) break;
          offset += written;
        }
      },
    });
  }

  async setSignals(signals: SerialOutputSignals = {}): Promise<void> {
    if (this._handle === null) {
      throw new DOMException("The serial port is not open.", "InvalidStateError");
    }
    let mask = 0;
    let vals = 0;
    if (signals.dataTerminalReady !== undefined) {
      mask |= 1;
      if (signals.dataTerminalReady) vals |= 1;
    }
    if (signals.requestToSend !== undefined) {
      mask |= 2;
      if (signals.requestToSend) vals |= 2;
    }
    if (signals.break !== undefined) {
      mask |= 4;
      if (signals.break) vals |= 4;
    }
    if (!raw.serialSignalsSet(this._handle, mask, vals)) {
      throw new DOMException("Failed to set serial signals.", "NetworkError");
    }
  }

  async getSignals(): Promise<SerialInputSignals> {
    if (this._handle === null) {
      throw new DOMException("The serial port is not open.", "InvalidStateError");
    }
    const bits = raw.serialSignalsGet(this._handle);
    return {
      clearToSend: (bits & 1) !== 0,
      dataSetReady: (bits & 2) !== 0,
      dataCarrierDetect: (bits & 4) !== 0,
      ringIndicator: (bits & 8) !== 0,
    };
  }

  async close(): Promise<void> {
    if (this._readable !== null && this._readable.locked) {
      throw new TypeError("Cannot close a SerialPort while its readable stream is locked.");
    }
    if (this._writable !== null && this._writable.locked) {
      throw new TypeError("Cannot close a SerialPort while its writable stream is locked.");
    }
    if (this._readTimer !== null) {
      clearInterval(this._readTimer);
      this._readTimer = null;
    }
    const h = this._handle;
    this._handle = null;
    this._readable = null;
    this._writable = null;
    if (h !== null) raw.serialClose(h);
  }

  async forget(): Promise<void> {
    await this.close();
  }
}

function parseHexOrDec(text: string): number | undefined {
  if (text === "") return undefined;
  const n = Number.parseInt(text, 16);
  return Number.isFinite(n) ? n : undefined;
}

function matchesSerialFilters(info: SerialPortInfo, filters?: SerialPortFilter[]): boolean {
  if (filters === undefined || filters.length === 0) return true;
  for (let i = 0; i < filters.length; i++) {
    const f = filters[i]!;
    if (f.usbVendorId !== undefined && info.usbVendorId !== f.usbVendorId) continue;
    if (f.usbProductId !== undefined && info.usbProductId !== f.usbProductId) continue;
    return true;
  }
  return false;
}

export class Serial extends EventTarget {
  private _ports = new Map<string, SerialPort>();

  onconnect: ((ev: Event) => void) | null = null;
  ondisconnect: ((ev: Event) => void) | null = null;

  async getPorts(): Promise<SerialPort[]> {
    const rows = raw.serialList();
    const out: SerialPort[] = [];
    for (let i = 0; i < rows.length; i++) {
      const parts = rows[i]!.split("\t");
      const path = parts[0] ?? "";
      if (path === "") continue;
      let port = this._ports.get(path);
      if (port === undefined) {
        const info: SerialPortInfo = {
          usbVendorId: parseHexOrDec(parts[1] ?? ""),
          usbProductId: parseHexOrDec(parts[2] ?? ""),
          path,
        };
        port = new SerialPort(path, info);
        this._ports.set(path, port);
      }
      out.push(port);
    }
    return out;
  }

  async requestPort(options: SerialPortRequestOptions = {}): Promise<SerialPort> {
    const ports = await this.getPorts();
    for (let i = 0; i < ports.length; i++) {
      if (matchesSerialFilters(ports[i]!.getInfo(), options.filters)) {
        return ports[i]!;
      }
    }
    throw new DOMException("No matching serial port found.", "NotFoundError");
  }
}

/// Opens a POSIX PTY loopback pair (`[masterPort, slavePort]`) for deterministic
/// end-to-end Web Serial testing over the OS TTY driver without external cables.
export function createSerialLoopback(): [SerialPort, SerialPort] {
  const paths: string[] = [];
  const masterHandle = raw.serialPtyOpen(paths);
  if (masterHandle === null || paths.length === 0) {
    throw new DOMException("Could not allocate POSIX PTY loopback pair.", "OperationError");
  }
  const slavePath = paths[0]!;
  const master = new SerialPort("pty:master", { path: "pty:master" }, masterHandle);
  const slave = new SerialPort(slavePath, { path: slavePath }, null);
  return [master, slave];
}

export const serial = new Serial();
