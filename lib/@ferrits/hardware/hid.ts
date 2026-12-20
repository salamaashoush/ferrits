// W3C WebHID API (`navigator.hid`, `HID`, `HIDDevice`, `HIDInputReportEvent`,
// `HIDConnectionEvent`) over Linux `hidraw` primitives in `runtime/hardware.c`
// plus a pure-TypeScript USB HID Report Descriptor parser.

import * as raw from "ferrits:hardware/raw";

export interface HIDDeviceFilter {
  vendorId?: number;
  productId?: number;
  usagePage?: number;
  usage?: number;
}

export interface HIDDeviceRequestOptions {
  filters: HIDDeviceFilter[];
  exclusionFilters?: HIDDeviceFilter[];
}

export interface HIDReportItem {
  isAbsolute: boolean;
  isArray: boolean;
  isBufferedBytes: boolean;
  isConstant: boolean;
  isLinear: boolean;
  isRange: boolean;
  isVolatile: boolean;
  hasNull: boolean;
  hasPreferredState: boolean;
  wrap: boolean;
  usages: number[];
  usageMinimum: number;
  usageMaximum: number;
  reportSize: number;
  reportCount: number;
  unitExponent: number;
  unitSystem: string;
  logicalMinimum: number;
  logicalMaximum: number;
  physicalMinimum: number;
  physicalMaximum: number;
}

export interface HIDReportInfo {
  reportId: number;
  items: HIDReportItem[];
}

export interface HIDCollectionInfo {
  usagePage: number;
  usage: number;
  type: number;
  children: HIDCollectionInfo[];
  inputReports: HIDReportInfo[];
  outputReports: HIDReportInfo[];
  featureReports: HIDReportInfo[];
}

/// Parses a standard USB HID Report Descriptor byte buffer into WebHID
/// `HIDCollectionInfo[]` (USB HID 1.11 Section 6.2.2).
export function parseHIDReportDescriptor(bytes: Uint8Array): HIDCollectionInfo[] {
  const roots: HIDCollectionInfo[] = [];
  const stack: HIDCollectionInfo[] = [];

  let usagePage = 0;
  let reportId = 0;
  let reportSize = 0;
  let reportCount = 0;
  let logicalMin = 0;
  let logicalMax = 0;
  let physicalMin = 0;
  let physicalMax = 0;
  let unitExponent = 0;
  let unitCode = 0;

  interface GlobalState {
    usagePage: number;
    reportId: number;
    reportSize: number;
    reportCount: number;
    logicalMin: number;
    logicalMax: number;
    physicalMin: number;
    physicalMax: number;
    unitExponent: number;
    unitCode: number;
  }
  const globalStack: GlobalState[] = [];

  let localUsages: number[] = [];
  let localUsageMin = 0;
  let localUsageMax = 0;

  const signExtend = (val: number, size: number): number => {
    if (size === 1 && (val & 0x80)) return val - 0x100;
    if (size === 2 && (val & 0x8000)) return val - 0x10000;
    if (size === 4 && (val & 0x80000000)) return val - 0x100000000;
    return val;
  };

  let i = 0;
  while (i < bytes.byteLength) {
    const prefix = bytes[i++]!;
    if (prefix === 0xfe) {
      // Long item
      if (i + 2 > bytes.byteLength) break;
      const dataSize = bytes[i]!;
      i += 2 + dataSize;
      continue;
    }
    const sizeCode = prefix & 0x03;
    const size = sizeCode === 3 ? 4 : sizeCode;
    const itemType = (prefix >>> 2) & 0x03;
    const tag = (prefix >>> 4) & 0x0f;
    if (i + size > bytes.byteLength) break;
    let val = 0;
    for (let k = 0; k < size; k++) {
      val |= (bytes[i + k]! << (k * 8));
    }
    val = val >>> 0;
    i += size;

    if (itemType === 1) {
      // Global items (including Push=0xA and Pop=0xB per USB HID 1.11 Section 6.2.2.7)
      if (tag === 0) usagePage = val;
      else if (tag === 1) logicalMin = signExtend(val, size);
      else if (tag === 2) logicalMax = signExtend(val, size);
      else if (tag === 3) physicalMin = signExtend(val, size);
      else if (tag === 4) physicalMax = signExtend(val, size);
      else if (tag === 5) unitExponent = signExtend(val, size);
      else if (tag === 6) unitCode = val;
      else if (tag === 7) reportSize = val;
      else if (tag === 8) reportId = val;
      else if (tag === 9) reportCount = val;
      else if (tag === 0x0a) {
        globalStack.push({
          usagePage, reportId, reportSize, reportCount,
          logicalMin, logicalMax, physicalMin, physicalMax, unitExponent, unitCode,
        });
      } else if (tag === 0x0b && globalStack.length > 0) {
        const g = globalStack.pop()!;
        usagePage = g.usagePage;
        reportId = g.reportId;
        reportSize = g.reportSize;
        reportCount = g.reportCount;
        logicalMin = g.logicalMin;
        logicalMax = g.logicalMax;
        physicalMin = g.physicalMin;
        physicalMax = g.physicalMax;
        unitExponent = g.unitExponent;
        unitCode = g.unitCode;
      }
    } else if (itemType === 2) {
      // Local items
      if (tag === 0) localUsages.push(size <= 2 ? ((usagePage << 16) | val) : val);
      else if (tag === 1) localUsageMin = size <= 2 ? ((usagePage << 16) | val) : val;
      else if (tag === 2) localUsageMax = size <= 2 ? ((usagePage << 16) | val) : val;
    } else if (itemType === 0) {
      // Main items
      if (tag === 0x0a) {
        // Collection
        const usage = localUsages.length > 0 ? (localUsages[0]! & 0xffff) : 0;
        const col: HIDCollectionInfo = {
          usagePage,
          usage,
          type: val,
          children: [],
          inputReports: [],
          outputReports: [],
          featureReports: [],
        };
        if (stack.length > 0) stack[stack.length - 1]!.children.push(col);
        else roots.push(col);
        stack.push(col);
      } else if (tag === 0x0c) {
        // End Collection
        if (stack.length > 0) stack.pop();
      } else if (tag === 0x08 || tag === 0x09 || tag === 0x0b) {
        // Input (8), Output (9), Feature (11)
        const cur = stack.length > 0 ? stack[stack.length - 1]! : null;
        if (cur !== null) {
          const item: HIDReportItem = {
            isConstant: (val & 0x01) !== 0,
            isArray: (val & 0x02) === 0,
            isAbsolute: (val & 0x04) === 0,
            wrap: (val & 0x08) !== 0,
            isLinear: (val & 0x10) === 0,
            hasPreferredState: (val & 0x20) === 0,
            hasNull: (val & 0x40) !== 0,
            isVolatile: (val & 0x80) !== 0,
            isBufferedBytes: (val & 0x100) !== 0,
            isRange: localUsageMax > localUsageMin,
            usages: localUsages.slice(),
            usageMinimum: localUsageMin,
            usageMaximum: localUsageMax,
            reportSize,
            reportCount,
            unitExponent,
            unitSystem: "none",
            logicalMinimum: logicalMin,
            logicalMaximum: logicalMax,
            physicalMinimum: physicalMin,
            physicalMaximum: physicalMax,
          };
          const list = tag === 0x08 ? cur.inputReports : (tag === 0x09 ? cur.outputReports : cur.featureReports);
          let report: HIDReportInfo | null = null;
          for (let r = 0; r < list.length; r++) {
            if (list[r]!.reportId === reportId) {
              report = list[r]!;
              break;
            }
          }
          if (report === null) {
            report = { reportId, items: [] };
            list.push(report);
          }
          report.items.push(item);
        }
      }
      localUsages = [];
      localUsageMin = 0;
      localUsageMax = 0;
    }
  }
  return roots;
}

export class HIDInputReportEvent extends Event {
  readonly device: HIDDevice;
  readonly reportId: number;
  readonly data: DataView;

  constructor(device: HIDDevice, reportId: number, data: DataView) {
    super("inputreport");
    this.device = device;
    this.reportId = reportId;
    this.data = data;
  }
}

export class HIDConnectionEvent extends Event {
  readonly device: HIDDevice;

  constructor(type: string, init: { device: HIDDevice }) {
    super(type);
    this.device = init.device;
  }
}

export class HIDDevice extends EventTarget {
  private readonly _path: string;
  readonly vendorId: number;
  readonly productId: number;
  readonly productName: string;
  private _collections: HIDCollectionInfo[] = [];
  private _handle: MediaValue | null = null;
  private _timer: ReturnType<typeof setInterval> | null = null;
  private _usesReportIds = false;

  oninputreport: ((ev: HIDInputReportEvent) => void) | null = null;

  constructor(path: string, vendorId: number, productId: number, productName: string) {
    super();
    this._path = path;
    this.vendorId = vendorId;
    this.productId = productId;
    this.productName = productName;
    // Populate collections pre-open from sysfs report_descriptor (W3C WebHID)
    const preDesc = raw.hidSysfsDescriptor(path);
    if (preDesc.byteLength > 0) {
      this._collections = parseHIDReportDescriptor(preDesc);
      this._usesReportIds = this._collections.some((c) =>
        c.inputReports.some((r) => r.reportId !== 0));
    }
  }

  get opened(): boolean { return this._handle !== null; }
  get collections(): HIDCollectionInfo[] { return this._collections; }

  async open(): Promise<void> {
    if (this._handle !== null) return;
    const h = raw.hidOpen(this._path);
    if (h === null) {
      throw new DOMException(`Failed to open HID device '${this._path}'`, "NotAllowedError");
    }
    this._handle = h;
    const desc = raw.hidDescriptor(h);
    if (desc.byteLength > 0) {
      this._collections = parseHIDReportDescriptor(desc);
      this._usesReportIds = this._collections.some((c) =>
        c.inputReports.some((r) => r.reportId !== 0));
    }
    const scratch = new Uint8Array(4096);
    this._timer = setInterval(() => {
      const cur = this._handle;
      if (cur === null) return;
      const n = raw.serialRead(cur, scratch);
      if (n <= 0) return;
      const reportId = this._usesReportIds ? scratch[0]! : 0;
      const payload = this._usesReportIds ? scratch.slice(1, n) : scratch.slice(0, n);
      const view = new DataView(payload.buffer, payload.byteOffset, payload.byteLength);
      const ev = new HIDInputReportEvent(this, reportId, view);
      if (this.oninputreport !== null) this.oninputreport(ev);
      this.dispatchEvent(ev);
    }, 4);
  }

  async close(): Promise<void> {
    if (this._timer !== null) {
      clearInterval(this._timer);
      this._timer = null;
    }
    const h = this._handle;
    this._handle = null;
    if (h !== null) raw.serialClose(h);
  }

  async forget(): Promise<void> {
    await this.close();
  }

  async sendReport(reportId: number, data: Uint8Array | ArrayBuffer): Promise<void> {
    if (this._handle === null) {
      throw new DOMException("HID device is not open.", "InvalidStateError");
    }
    const bytes = data instanceof Uint8Array ? data : new Uint8Array(data);
    const packet = new Uint8Array(bytes.byteLength + 1);
    packet[0] = reportId & 0xff;
    packet.set(bytes, 1);
    if (raw.serialWrite(this._handle, packet) < 0) {
      throw new DOMException("Failed to write HID output report.", "NotAllowedError");
    }
  }

  async sendFeatureReport(reportId: number, data: Uint8Array | ArrayBuffer): Promise<void> {
    if (this._handle === null) {
      throw new DOMException("HID device is not open.", "InvalidStateError");
    }
    const bytes = data instanceof Uint8Array ? data : new Uint8Array(data);
    const packet = new Uint8Array(bytes.byteLength + 1);
    packet[0] = reportId & 0xff;
    packet.set(bytes, 1);
    if (!raw.hidFeatureSend(this._handle, packet)) {
      throw new DOMException("Failed to send HID feature report.", "NotAllowedError");
    }
  }

  async receiveFeatureReport(reportId: number): Promise<DataView> {
    if (this._handle === null) {
      throw new DOMException("HID device is not open.", "InvalidStateError");
    }
    const buf = new Uint8Array(4096);
    const n = raw.hidFeatureRecv(this._handle, reportId & 0xff, buf);
    if (n < 0) {
      throw new DOMException("Failed to receive HID feature report.", "NotAllowedError");
    }
    const out = buf.slice(0, n);
    return new DataView(out.buffer, out.byteOffset, out.byteLength);
  }
}

function matchesHidFilter(dev: HIDDevice, filters: HIDDeviceFilter[]): boolean {
  if (filters.length === 0) return true;
  for (let i = 0; i < filters.length; i++) {
    const f = filters[i]!;
    if (f.vendorId !== undefined && dev.vendorId !== f.vendorId) continue;
    if (f.productId !== undefined && dev.productId !== f.productId) continue;
    if (f.usagePage !== undefined || f.usage !== undefined) {
      let matched = false;
      for (let c = 0; c < dev.collections.length; c++) {
        const col = dev.collections[c]!;
        if (f.usagePage !== undefined && col.usagePage !== f.usagePage) continue;
        if (f.usage !== undefined && col.usage !== f.usage) continue;
        matched = true;
        break;
      }
      if (!matched) continue;
    }
    return true;
  }
  return false;
}

export class HID extends EventTarget {
  private _devices = new Map<string, HIDDevice>();

  onconnect: ((ev: HIDConnectionEvent) => void) | null = null;
  ondisconnect: ((ev: HIDConnectionEvent) => void) | null = null;

  async getDevices(): Promise<HIDDevice[]> {
    const rows = raw.hidList();
    const out: HIDDevice[] = [];
    for (let i = 0; i < rows.length; i++) {
      const parts = rows[i]!.split("\t");
      const path = parts[0] ?? "";
      if (path === "") continue;
      let dev = this._devices.get(path);
      if (dev === undefined) {
        const vid = Number(parts[1] ?? "0") || 0;
        const pid = Number(parts[2] ?? "0") || 0;
        const name = parts[3] ?? "";
        dev = new HIDDevice(path, vid, pid, name);
        this._devices.set(path, dev);
      }
      out.push(dev);
    }
    return out;
  }

  async requestDevice(options: HIDDeviceRequestOptions): Promise<HIDDevice[]> {
    const all = await this.getDevices();
    return all.filter((d) => matchesHidFilter(d, options.filters));
  }
}

export const hid = new HID();
