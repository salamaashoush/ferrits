// W3C WebUSB API (`navigator.usb`, `USB`, `USBDevice`, `USBConnectionEvent`,
// `USBInTransferResult`, `USBOutTransferResult`) over `libusb-1.0` primitives
// in `runtime/hardware.c`.

import * as raw from "tsllvm:hardware/raw";

export type USBTransferStatus = "ok" | "stall" | "babble";
export type USBRequestType = "standard" | "class" | "vendor";
export type USBRecipient = "device" | "interface" | "endpoint" | "other";
export type USBDirection = "in" | "out";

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
  }

  get opened(): boolean { return this._handle !== null; }

  private _requireOpen(): MediaValue {
    if (this._handle === null) {
      throw new DOMException("The USB device must be opened first.", "InvalidStateError");
    }
    return this._handle;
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
    if (h !== null) raw.usbClose(h);
  }

  async forget(): Promise<void> {
    await this.close();
  }

  async selectConfiguration(configurationValue: number): Promise<void> {
    const rc = raw.usbCtl(this._requireOpen(), 0, configurationValue, 0);
    if (rc < 0) throw new DOMException("Failed to select USB configuration.", "NetworkError");
  }

  async claimInterface(interfaceNumber: number): Promise<void> {
    const rc = raw.usbCtl(this._requireOpen(), 1, interfaceNumber, 0);
    if (rc < 0) throw new DOMException("Unable to claim USB interface.", "NetworkError");
  }

  async releaseInterface(interfaceNumber: number): Promise<void> {
    const rc = raw.usbCtl(this._requireOpen(), 2, interfaceNumber, 0);
    if (rc < 0) throw new DOMException("Unable to release USB interface.", "NetworkError");
  }

  async selectAlternateInterface(interfaceNumber: number, alternateSetting: number): Promise<void> {
    const rc = raw.usbCtl(this._requireOpen(), 3, interfaceNumber, alternateSetting);
    if (rc < 0) throw new DOMException("Unable to select alternate USB interface.", "NetworkError");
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
    const ep = (endpointNumber & 0x0f) | 0x80;
    const buf = new Uint8Array(Math.max(0, Math.floor(length)));
    const n = raw.usbTransfer(h, ep, buf, false);
    if (n < 0) return new USBInTransferResult(n === -9 ? "stall" : "babble", null);
    const slice = buf.slice(0, n);
    return new USBInTransferResult("ok", new DataView(slice.buffer, slice.byteOffset, slice.byteLength));
  }

  async transferOut(endpointNumber: number, data: Uint8Array | ArrayBuffer): Promise<USBOutTransferResult> {
    const h = this._requireOpen();
    const ep = endpointNumber & 0x0f;
    const buf = data instanceof Uint8Array ? data : new Uint8Array(data);
    const n = raw.usbTransfer(h, ep, buf, false);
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
