// W3C WebUSB API (`navigator.usb`, `USB`, `USBDevice`, `USBConfiguration`,
// `USBInterface`, `USBAlternateInterface`, `USBEndpoint`, `USBConnectionEvent`,
// `USBInTransferResult`, `USBOutTransferResult`) over `libusb-1.0` primitives
// in `runtime/hardware.c`.

import * as raw from "ferrits:hardware/raw";

export type USBTransferStatus = "ok" | "stall" | "babble";
export type USBRequestType = "standard" | "class" | "vendor";
export type USBRecipient = "device" | "interface" | "endpoint" | "other";
export type USBDirection = "in" | "out";
export type USBEndpointType = "bulk" | "interrupt" | "isochronous";

export interface USBDeviceFilter {
  vendorId?: number;
  productId?: number;
  classCode?: number;
  subclassCode?: number;
  protocolCode?: number;
  serialNumber?: string;
}

export interface USBDeviceRequestOptions {
  filters: USBDeviceFilter[];
  exclusionFilters?: USBDeviceFilter[];
}

export interface USBControlTransferParameters {
  requestType: USBRequestType;
  recipient: USBRecipient;
  request: number;
  value: number;
  index: number;
}

export class USBEndpoint {
  readonly endpointNumber: number;
  readonly direction: USBDirection;
  readonly type: USBEndpointType;
  readonly packetSize: number;

  constructor(endpointNumber: number, direction: USBDirection, type: USBEndpointType, packetSize: number) {
    this.endpointNumber = endpointNumber;
    this.direction = direction;
    this.type = type;
    this.packetSize = packetSize;
  }
}

export class USBAlternateInterface {
  readonly alternateSetting: number;
  readonly interfaceClass: number;
  readonly interfaceSubclass: number;
  readonly interfaceProtocol: number;
  readonly interfaceName: string | null = null;
  readonly endpoints: USBEndpoint[];

  constructor(
    alternateSetting: number,
    interfaceClass: number,
    interfaceSubclass: number,
    interfaceProtocol: number,
    endpoints: USBEndpoint[],
  ) {
    this.alternateSetting = alternateSetting;
    this.interfaceClass = interfaceClass;
    this.interfaceSubclass = interfaceSubclass;
    this.interfaceProtocol = interfaceProtocol;
    this.endpoints = endpoints;
  }
}

export class USBInterface {
  readonly interfaceNumber: number;
  readonly alternates: USBAlternateInterface[];
  _alternate: USBAlternateInterface;
  _claimed = false;

  constructor(interfaceNumber: number, alternates: USBAlternateInterface[]) {
    this.interfaceNumber = interfaceNumber;
    this.alternates = alternates;
    this._alternate = alternates[0]!;
  }

  get alternate(): USBAlternateInterface { return this._alternate; }
  get claimed(): boolean { return this._claimed; }
}

export class USBConfiguration {
  readonly configurationValue: number;
  readonly configurationName: string | null = null;
  readonly interfaces: USBInterface[];

  constructor(configurationValue: number, interfaces: USBInterface[]) {
    this.configurationValue = configurationValue;
    this.interfaces = interfaces;
  }
}

export class USBInTransferResult {
  readonly status: USBTransferStatus;
  readonly data: DataView | null;

  constructor(status: USBTransferStatus, data: DataView | null = null) {
    this.status = status;
    this.data = data;
  }
}

export class USBOutTransferResult {
  readonly status: USBTransferStatus;
  readonly bytesWritten: number;

  constructor(status: USBTransferStatus, bytesWritten: number = 0) {
    this.status = status;
    this.bytesWritten = bytesWritten;
  }
}

export class USBConnectionEvent extends Event {
  readonly device: USBDevice;

  constructor(type: string, init: { device: USBDevice }) {
    super(type);
    this.device = init.device;
  }
}

function parseConfigurations(rows: string[]): USBConfiguration[] {
  const configs: USBConfiguration[] = [];
  let curCfgVal: number | null = null;
  let curIfaces = new Map<number, USBAlternateInterface[]>();
  let curEndpoints: USBEndpoint[] | null = null;

  const flushCfg = (): void => {
    if (curCfgVal === null) return;
    const ifaces: USBInterface[] = [];
    for (const [num, alts] of curIfaces) {
      if (alts.length > 0) ifaces.push(new USBInterface(num, alts));
    }
    configs.push(new USBConfiguration(curCfgVal, ifaces));
    curCfgVal = null;
    curIfaces = new Map();
    curEndpoints = null;
  };

  for (let i = 0; i < rows.length; i++) {
    const p = rows[i]!.split("\t");
    if (p[0] === "cfg") {
      flushCfg();
      curCfgVal = Number(p[1] ?? "1") || 1;
    } else if (p[0] === "alt") {
      const ifNum = Number(p[1] ?? "0") || 0;
      const altSetting = Number(p[2] ?? "0") || 0;
      const cls = Number(p[3] ?? "0") || 0;
      const sub = Number(p[4] ?? "0") || 0;
      const proto = Number(p[5] ?? "0") || 0;
      const eps: USBEndpoint[] = [];
      curEndpoints = eps;
      let list = curIfaces.get(ifNum);
      if (list === undefined) {
        list = [];
        curIfaces.set(ifNum, list);
      }
      list.push(new USBAlternateInterface(altSetting, cls, sub, proto, eps));
    } else if (p[0] === "ep" && curEndpoints !== null) {
      const epNum = Number(p[1] ?? "0") || 0;
      const dir: USBDirection = p[2] === "in" ? "in" : "out";
      const tRaw = p[3] ?? "bulk";
      const epType: USBEndpointType = tRaw === "interrupt"
        ? "interrupt"
        : (tRaw === "isochronous" ? "isochronous" : "bulk");
      const maxPkt = Number(p[4] ?? "64") || 64;
      curEndpoints.push(new USBEndpoint(epNum, dir, epType, maxPkt));
    }
  }
  flushCfg();
  return configs;
}

function encodeControlReqType(isIn: boolean, params: USBControlTransferParameters): number {
  let bm = isIn ? 0x80 : 0x00;
  if (params.requestType === "class") bm |= 0x20;
  else if (params.requestType === "vendor") bm |= 0x40;
  if (params.recipient === "interface") bm |= 0x01;
  else if (params.recipient === "endpoint") bm |= 0x02;
  else if (params.recipient === "other") bm |= 0x03;
  return bm;
}

export class USBDevice {
  private readonly _busAddr: string;
  readonly usbVersionMajor: number;
  readonly usbVersionMinor: number;
  readonly usbVersionSubminor: number;
  readonly deviceClass: number;
  readonly deviceSubclass: number;
  readonly deviceProtocol: number;
  readonly vendorId: number;
  readonly productId: number;
  readonly deviceVersionMajor: number;
  readonly deviceVersionMinor: number;
  readonly deviceVersionSubminor: number;
  readonly manufacturerName: string | null;
  readonly productName: string | null;
  readonly serialNumber: string | null;
  readonly configurations: USBConfiguration[];
  private _configuration: USBConfiguration | null;
  private _handle: MediaValue | null = null;

  constructor(
    busAddr: string,
    vendorId: number,
    productId: number,
    deviceClass: number,
    deviceSubclass: number,
    deviceProtocol: number,
    bcdUSB: number,
    bcdDevice: number,
    manufacturerName: string | null,
    productName: string | null,
    serialNumber: string | null,
    configurations: USBConfiguration[],
  ) {
    this._busAddr = busAddr;
    this.vendorId = vendorId;
    this.productId = productId;
    this.deviceClass = deviceClass;
    this.deviceSubclass = deviceSubclass;
    this.deviceProtocol = deviceProtocol;
    this.usbVersionMajor = (bcdUSB >>> 8) & 0xff;
    this.usbVersionMinor = (bcdUSB >>> 4) & 0x0f;
    this.usbVersionSubminor = bcdUSB & 0x0f;
    this.deviceVersionMajor = (bcdDevice >>> 8) & 0xff;
    this.deviceVersionMinor = (bcdDevice >>> 4) & 0x0f;
    this.deviceVersionSubminor = bcdDevice & 0x0f;
    this.manufacturerName = manufacturerName !== "" ? manufacturerName : null;
    this.productName = productName !== "" ? productName : null;
    this.serialNumber = serialNumber !== "" ? serialNumber : null;
    this.configurations = configurations;
    this._configuration = configurations.length > 0 ? configurations[0]! : null;
  }

  get opened(): boolean { return this._handle !== null; }
  get configuration(): USBConfiguration | null { return this._configuration; }

  private _requireOpen(): MediaValue {
    if (this._handle === null) {
      throw new DOMException("The USB device must be opened first.", "InvalidStateError");
    }
    return this._handle;
  }

  private _isInterruptEndpoint(endpointNumber: number, direction: USBDirection): boolean {
    const cfg = this._configuration;
    if (cfg === null) return false;
    for (let i = 0; i < cfg.interfaces.length; i++) {
      const eps = cfg.interfaces[i]!.alternate.endpoints;
      for (let e = 0; e < eps.length; e++) {
        const ep = eps[e]!;
        if (ep.endpointNumber === endpointNumber && ep.direction === direction) {
          return ep.type === "interrupt";
        }
      }
    }
    return false;
  }

  async open(): Promise<void> {
    if (this._handle !== null) return;
    const h = raw.usbOpen(this._busAddr);
    if (h === null) {
      throw new DOMException(`Failed to open USB device '${this._busAddr}'`, "SecurityError");
    }
    this._handle = h;
  }

  async close(): Promise<void> {
    const h = this._handle;
    this._handle = null;
    if (this._configuration !== null) {
      for (let i = 0; i < this._configuration.interfaces.length; i++) {
        this._configuration.interfaces[i]!._claimed = false;
      }
    }
    if (h !== null) raw.usbClose(h);
  }

  async forget(): Promise<void> {
    await this.close();
  }

  async selectConfiguration(configurationValue: number): Promise<void> {
    const rc = raw.usbCtl(this._requireOpen(), 0, configurationValue, 0);
    if (rc < 0) throw new DOMException("Failed to select USB configuration.", "NetworkError");
    for (let i = 0; i < this.configurations.length; i++) {
      if (this.configurations[i]!.configurationValue === configurationValue) {
        this._configuration = this.configurations[i]!;
        break;
      }
    }
  }

  async claimInterface(interfaceNumber: number): Promise<void> {
    const rc = raw.usbCtl(this._requireOpen(), 1, interfaceNumber, 0);
    if (rc < 0) throw new DOMException("Unable to claim USB interface.", "NetworkError");
    const cfg = this._configuration;
    if (cfg !== null) {
      for (let i = 0; i < cfg.interfaces.length; i++) {
        if (cfg.interfaces[i]!.interfaceNumber === interfaceNumber) {
          cfg.interfaces[i]!._claimed = true;
          break;
        }
      }
    }
  }

  async releaseInterface(interfaceNumber: number): Promise<void> {
    const rc = raw.usbCtl(this._requireOpen(), 2, interfaceNumber, 0);
    if (rc < 0) throw new DOMException("Unable to release USB interface.", "NetworkError");
    const cfg = this._configuration;
    if (cfg !== null) {
      for (let i = 0; i < cfg.interfaces.length; i++) {
        if (cfg.interfaces[i]!.interfaceNumber === interfaceNumber) {
          cfg.interfaces[i]!._claimed = false;
          break;
        }
      }
    }
  }

  async selectAlternateInterface(interfaceNumber: number, alternateSetting: number): Promise<void> {
    const rc = raw.usbCtl(this._requireOpen(), 3, interfaceNumber, alternateSetting);
    if (rc < 0) throw new DOMException("Unable to select alternate USB interface.", "NetworkError");
    const cfg = this._configuration;
    if (cfg !== null) {
      for (let i = 0; i < cfg.interfaces.length; i++) {
        const ifc = cfg.interfaces[i]!;
        if (ifc.interfaceNumber === interfaceNumber) {
          for (let a = 0; a < ifc.alternates.length; a++) {
            if (ifc.alternates[a]!.alternateSetting === alternateSetting) {
              ifc._alternate = ifc.alternates[a]!;
              break;
            }
          }
          break;
        }
      }
    }
  }

  async clearHalt(direction: USBDirection, endpointNumber: number): Promise<void> {
    const ep = (endpointNumber & 0x0f) | (direction === "in" ? 0x80 : 0x00);
    const rc = raw.usbCtl(this._requireOpen(), 4, ep, 0);
    if (rc < 0) throw new DOMException("Unable to clear USB halt.", "NetworkError");
  }

  async reset(): Promise<void> {
    const rc = raw.usbCtl(this._requireOpen(), 5, 0, 0);
    if (rc < 0) throw new DOMException("Unable to reset USB device.", "NetworkError");
  }

  async controlTransferIn(setup: USBControlTransferParameters, length: number): Promise<USBInTransferResult> {
    const h = this._requireOpen();
    const buf = new Uint8Array(Math.max(0, Math.floor(length)));
    const n = raw.usbControl(h, encodeControlReqType(true, setup), setup.request, setup.value, setup.index, buf);
    if (n < 0) return new USBInTransferResult(n === -9 ? "stall" : "babble", null);
    const slice = buf.slice(0, n);
    return new USBInTransferResult("ok", new DataView(slice.buffer, slice.byteOffset, slice.byteLength));
  }

  async controlTransferOut(setup: USBControlTransferParameters, data?: Uint8Array | ArrayBuffer): Promise<USBOutTransferResult> {
    const h = this._requireOpen();
    const buf = data === undefined
      ? new Uint8Array(0)
      : (data instanceof Uint8Array ? data : new Uint8Array(data));
    const n = raw.usbControl(h, encodeControlReqType(false, setup), setup.request, setup.value, setup.index, buf);
    if (n < 0) return new USBOutTransferResult(n === -9 ? "stall" : "babble", 0);
    return new USBOutTransferResult("ok", n);
  }

  async transferIn(endpointNumber: number, length: number): Promise<USBInTransferResult> {
    const h = this._requireOpen();
    const epNum = endpointNumber & 0x0f;
    const isInterrupt = this._isInterruptEndpoint(epNum, "in");
    const buf = new Uint8Array(Math.max(0, Math.floor(length)));
    const n = raw.usbTransfer(h, epNum | 0x80, buf, isInterrupt);
    if (n < 0) return new USBInTransferResult(n === -9 ? "stall" : "babble", null);
    const slice = buf.slice(0, n);
    return new USBInTransferResult("ok", new DataView(slice.buffer, slice.byteOffset, slice.byteLength));
  }

  async transferOut(endpointNumber: number, data: Uint8Array | ArrayBuffer): Promise<USBOutTransferResult> {
    const h = this._requireOpen();
    const epNum = endpointNumber & 0x0f;
    const isInterrupt = this._isInterruptEndpoint(epNum, "out");
    const buf = data instanceof Uint8Array ? data : new Uint8Array(data);
    const n = raw.usbTransfer(h, epNum, buf, isInterrupt);
    if (n < 0) return new USBOutTransferResult(n === -9 ? "stall" : "babble", 0);
    return new USBOutTransferResult("ok", n);
  }
}

function matchesUsbFilter(dev: USBDevice, filters: USBDeviceFilter[]): boolean {
  if (filters.length === 0) return true;
  for (let i = 0; i < filters.length; i++) {
    const f = filters[i]!;
    if (f.vendorId !== undefined && dev.vendorId !== f.vendorId) continue;
    if (f.productId !== undefined && dev.productId !== f.productId) continue;
    if (f.classCode !== undefined && dev.deviceClass !== f.classCode) continue;
    if (f.subclassCode !== undefined && dev.deviceSubclass !== f.subclassCode) continue;
    if (f.protocolCode !== undefined && dev.deviceProtocol !== f.protocolCode) continue;
    if (f.serialNumber !== undefined && dev.serialNumber !== f.serialNumber) continue;
    return true;
  }
  return false;
}

export class USB extends EventTarget {
  private _devices = new Map<string, USBDevice>();

  onconnect: ((ev: USBConnectionEvent) => void) | null = null;
  ondisconnect: ((ev: USBConnectionEvent) => void) | null = null;

  async getDevices(): Promise<USBDevice[]> {
    const rows = raw.usbList();
    const out: USBDevice[] = [];
    for (let i = 0; i < rows.length; i++) {
      const p = rows[i]!.split("\t");
      const busAddr = p[0] ?? "";
      if (busAddr === "") continue;
      let dev = this._devices.get(busAddr);
      if (dev === undefined) {
        const configs = parseConfigurations(raw.usbConfigs(busAddr));
        dev = new USBDevice(
          busAddr,
          Number(p[1] ?? "0") || 0,
          Number(p[2] ?? "0") || 0,
          Number(p[3] ?? "0") || 0,
          Number(p[4] ?? "0") || 0,
          Number(p[5] ?? "0") || 0,
          Number(p[6] ?? "0") || 0,
          Number(p[7] ?? "0") || 0,
          p[8] ?? null,
          p[9] ?? null,
          p[10] ?? null,
          configs,
        );
        this._devices.set(busAddr, dev);
      }
      out.push(dev);
    }
    return out;
  }

  async requestDevice(options: USBDeviceRequestOptions): Promise<USBDevice> {
    const all = await this.getDevices();
    for (let i = 0; i < all.length; i++) {
      if (matchesUsbFilter(all[i]!, options.filters)) return all[i]!;
    }
    throw new DOMException("No matching USB device found.", "NotFoundError");
  }
}

export const usb = new USB();
