// W3C Web Bluetooth API (`navigator.bluetooth`, `Bluetooth`, `BluetoothDevice`,
// `BluetoothRemoteGATTServer`, `BluetoothRemoteGATTService`,
// `BluetoothRemoteGATTCharacteristic`, `BluetoothRemoteGATTDescriptor`,
// `BluetoothUUID`) over BlueZ D-Bus primitives in `runtime/hardware.c`.

import * as raw from "ferrits:hardware/raw";

export type BluetoothServiceUUID = number | string;
export type BluetoothCharacteristicUUID = number | string;
export type BluetoothDescriptorUUID = number | string;

const STANDARD_SERVICES = new Map<string, number>([
  ["generic_access", 0x1800],
  ["generic_attribute", 0x1801],
  ["immediate_alert", 0x1802],
  ["link_loss", 0x1803],
  ["tx_power", 0x1804],
  ["current_time", 0x1805],
  ["device_information", 0x180a],
  ["heart_rate", 0x180d],
  ["battery_service", 0x180f],
  ["human_interface_device", 0x1812],
  ["environmental_sensing", 0x181a],
]);

const STANDARD_CHARS = new Map<string, number>([
  ["gap.device_name", 0x2a00],
  ["gap.appearance", 0x2a01],
  ["battery_level", 0x2a19],
  ["manufacturer_name_string", 0x2a29],
  ["model_number_string", 0x2a24],
  ["serial_number_string", 0x2a25],
  ["firmware_revision_string", 0x2a26],
  ["heart_rate_measurement", 0x2a37],
  ["body_sensor_location", 0x2a38],
  ["hid_information", 0x2a4a],
  ["report_map", 0x2a4b],
  ["report", 0x2a4d],
]);

const STANDARD_DESCS = new Map<string, number>([
  ["gatt.characteristic_extended_properties", 0x2900],
  ["gatt.characteristic_user_description", 0x2901],
  ["gatt.client_characteristic_configuration", 0x2902],
  ["gatt.server_characteristic_configuration", 0x2903],
  ["gatt.characteristic_presentation_format", 0x2904],
  ["gatt.characteristic_aggregate_format", 0x2905],
  ["report_reference", 0x2908],
]);

const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

export const BluetoothUUID = {
  canonicalUUID(alias: number): string {
    const hex = (alias >>> 0).toString(16).padStart(8, "0");
    return `${hex}-0000-1000-8000-00805f9b34fb`;
  },
  getService(name: BluetoothServiceUUID): string {
    if (typeof name === "number") return BluetoothUUID.canonicalUUID(name);
    const lower = name.toLowerCase();
    const mapped = STANDARD_SERVICES.get(lower);
    if (mapped !== undefined) return BluetoothUUID.canonicalUUID(mapped);
    if (UUID_RE.test(lower)) return lower;
    throw new TypeError(`Invalid Bluetooth service UUID '${name}'`);
  },
  getCharacteristic(name: BluetoothCharacteristicUUID): string {
    if (typeof name === "number") return BluetoothUUID.canonicalUUID(name);
    const lower = name.toLowerCase();
    const mapped = STANDARD_CHARS.get(lower);
    if (mapped !== undefined) return BluetoothUUID.canonicalUUID(mapped);
    if (UUID_RE.test(lower)) return lower;
    throw new TypeError(`Invalid Bluetooth characteristic UUID '${name}'`);
  },
  getDescriptor(name: BluetoothDescriptorUUID): string {
    if (typeof name === "number") return BluetoothUUID.canonicalUUID(name);
    const lower = name.toLowerCase();
    const mapped = STANDARD_DESCS.get(lower);
    if (mapped !== undefined) return BluetoothUUID.canonicalUUID(mapped);
    if (UUID_RE.test(lower)) return lower;
    throw new TypeError(`Invalid Bluetooth descriptor UUID '${name}'`);
  },
};

export interface BluetoothLEScanFilter {
  services?: BluetoothServiceUUID[];
  name?: string;
  namePrefix?: string;
}

export interface RequestDeviceOptions {
  filters?: BluetoothLEScanFilter[];
  optionalServices?: BluetoothServiceUUID[];
  acceptAllDevices?: boolean;
}

export interface BluetoothCharacteristicProperties {
  readonly broadcast: boolean;
  readonly read: boolean;
  readonly writeWithoutResponse: boolean;
  readonly write: boolean;
  readonly notify: boolean;
  readonly indicate: boolean;
  readonly authenticatedSignedWrites: boolean;
  readonly reliableWrite: boolean;
  readonly writableAuxiliaries: boolean;
}

export class BluetoothRemoteGATTDescriptor {
  readonly characteristic: BluetoothRemoteGATTCharacteristic;
  readonly uuid: string;
  private readonly _path: string;
  private _value: DataView | null = null;

  constructor(characteristic: BluetoothRemoteGATTCharacteristic, path: string, uuid: string) {
    this.characteristic = characteristic;
    this._path = path;
    this.uuid = uuid.toLowerCase();
  }

  get value(): DataView | null { return this._value; }

  async readValue(): Promise<DataView> {
    const buf = new Uint8Array(512);
    const n = raw.btGattRead(this._path, true, buf);
    if (n < 0) throw new DOMException("GATT descriptor read failed.", "NetworkError");
    const slice = buf.slice(0, n);
    const dv = new DataView(slice.buffer, slice.byteOffset, slice.byteLength);
    this._value = dv;
    return dv;
  }

  async writeValue(value: Uint8Array | ArrayBuffer): Promise<void> {
    const bytes = value instanceof Uint8Array ? value : new Uint8Array(value);
    if (!raw.btGattWrite(this._path, true, bytes, true)) {
      throw new DOMException("GATT descriptor write failed.", "NetworkError");
    }
  }
}

export class BluetoothRemoteGATTCharacteristic extends EventTarget {
  readonly service: BluetoothRemoteGATTService;
  readonly uuid: string;
  readonly properties: BluetoothCharacteristicProperties;
  private readonly _path: string;
  private readonly _descriptors: BluetoothRemoteGATTDescriptor[];
  private _value: DataView | null = null;
  private _notifyTimer: ReturnType<typeof setInterval> | null = null;

  oncharacteristicvaluechanged: ((ev: Event) => void) | null = null;

  constructor(
    service: BluetoothRemoteGATTService,
    path: string,
    uuid: string,
    flags: string[],
    descriptors: BluetoothRemoteGATTDescriptor[],
  ) {
    super();
    this.service = service;
    this._path = path;
    this.uuid = uuid.toLowerCase();
    this._descriptors = descriptors;
    const has = (f: string): boolean => flags.indexOf(f) >= 0;
    this.properties = {
      broadcast: has("broadcast"),
      read: has("read"),
      writeWithoutResponse: has("write-without-response"),
      write: has("write"),
      notify: has("notify"),
      indicate: has("indicate"),
      authenticatedSignedWrites: has("authenticated-signed-writes"),
      reliableWrite: has("reliable-write"),
      writableAuxiliaries: has("writable-auxiliaries"),
    };
  }

  get value(): DataView | null { return this._value; }

  async getDescriptor(descriptor: BluetoothDescriptorUUID): Promise<BluetoothRemoteGATTDescriptor> {
    const target = BluetoothUUID.getDescriptor(descriptor);
    for (let i = 0; i < this._descriptors.length; i++) {
      if (this._descriptors[i]!.uuid === target) return this._descriptors[i]!;
    }
    throw new DOMException(`No descriptor matching '${target}' found.`, "NotFoundError");
  }

  async getDescriptors(descriptor?: BluetoothDescriptorUUID): Promise<BluetoothRemoteGATTDescriptor[]> {
    if (descriptor === undefined) return this._descriptors.slice();
    const target = BluetoothUUID.getDescriptor(descriptor);
    return this._descriptors.filter((d) => d.uuid === target);
  }

  async readValue(): Promise<DataView> {
    const buf = new Uint8Array(512);
    const n = raw.btGattRead(this._path, false, buf);
    if (n < 0) {
      throw new DOMException("GATT read operation failed.", "NetworkError");
    }
    const slice = buf.slice(0, n);
    const dv = new DataView(slice.buffer, slice.byteOffset, slice.byteLength);
    this._value = dv;
    const ev = new Event("characteristicvaluechanged");
    if (this.oncharacteristicvaluechanged !== null) this.oncharacteristicvaluechanged(ev);
    this.dispatchEvent(ev);
    return dv;
  }

  async writeValue(value: Uint8Array | ArrayBuffer): Promise<void> {
    await this.writeValueWithResponse(value);
  }

  async writeValueWithResponse(value: Uint8Array | ArrayBuffer): Promise<void> {
    const bytes = value instanceof Uint8Array ? value : new Uint8Array(value);
    if (!raw.btGattWrite(this._path, false, bytes, true)) {
      throw new DOMException("GATT writeWithResponse failed.", "NetworkError");
    }
  }

  async writeValueWithoutResponse(value: Uint8Array | ArrayBuffer): Promise<void> {
    const bytes = value instanceof Uint8Array ? value : new Uint8Array(value);
    if (!raw.btGattWrite(this._path, false, bytes, false)) {
      throw new DOMException("GATT writeWithoutResponse failed.", "NetworkError");
    }
  }

  async startNotifications(): Promise<BluetoothRemoteGATTCharacteristic> {
    if (this._notifyTimer !== null) return this;
    if (!raw.btGattNotify(this._path, true)) {
      throw new DOMException("Failed to start GATT notifications.", "NotSupportedError");
    }
    const scratch = new Uint8Array(512);
    this._notifyTimer = setInterval(() => {
      if (!this.service.device.gatt.connected) {
        this._stopPolling();
        return;
      }
      const n = raw.btGattPoll(this._path, scratch);
      if (n >= 0) {
        const slice = scratch.slice(0, n);
        this._value = new DataView(slice.buffer, slice.byteOffset, slice.byteLength);
        const ev = new Event("characteristicvaluechanged");
        if (this.oncharacteristicvaluechanged !== null) this.oncharacteristicvaluechanged(ev);
        this.dispatchEvent(ev);
      }
    }, 10);
    return this;
  }

  async stopNotifications(): Promise<BluetoothRemoteGATTCharacteristic> {
    this._stopPolling();
    raw.btGattNotify(this._path, false);
    return this;
  }

  _stopPolling(): void {
    if (this._notifyTimer !== null) {
      clearInterval(this._notifyTimer);
      this._notifyTimer = null;
    }
  }
}

export class BluetoothRemoteGATTService {
  readonly device: BluetoothDevice;
  readonly uuid: string;
  readonly isPrimary = true;
  private readonly _path: string;
  private readonly _chars: BluetoothRemoteGATTCharacteristic[];

  constructor(device: BluetoothDevice, path: string, uuid: string, chars: BluetoothRemoteGATTCharacteristic[]) {
    this.device = device;
    this._path = path;
    this.uuid = uuid.toLowerCase();
    this._chars = chars;
  }

  async getCharacteristic(characteristic: BluetoothCharacteristicUUID): Promise<BluetoothRemoteGATTCharacteristic> {
    const target = BluetoothUUID.getCharacteristic(characteristic);
    for (let i = 0; i < this._chars.length; i++) {
      if (this._chars[i]!.uuid === target) return this._chars[i]!;
    }
    throw new DOMException(`No characteristic matching '${target}' found.`, "NotFoundError");
  }

  async getCharacteristics(characteristic?: BluetoothCharacteristicUUID): Promise<BluetoothRemoteGATTCharacteristic[]> {
    if (characteristic === undefined) return this._chars.slice();
    const target = BluetoothUUID.getCharacteristic(characteristic);
    return this._chars.filter((c) => c.uuid === target);
  }
}

export class BluetoothRemoteGATTServer {
  readonly device: BluetoothDevice;
  private readonly _path: string;
  private _connected = false;

  constructor(device: BluetoothDevice, path: string) {
    this.device = device;
    this._path = path;
  }

  get connected(): boolean { return this._connected; }

  async connect(): Promise<BluetoothRemoteGATTServer> {
    if (!raw.btConnect(this._path, true)) {
      throw new DOMException(`Failed to connect to Bluetooth device '${this.device.id}'`, "NetworkError");
    }
    this._connected = true;
    return this;
  }

  disconnect(): void {
    if (!this._connected) return;
    this._connected = false;
    raw.btConnect(this._path, false);
    const ev = new Event("gattserverdisconnected");
    if (this.device.ongattserverdisconnected !== null) this.device.ongattserverdisconnected(ev);
    this.device.dispatchEvent(ev);
  }

  async getPrimaryServices(service?: BluetoothServiceUUID): Promise<BluetoothRemoteGATTService[]> {
    if (!this._connected) {
      throw new DOMException("GATT Server is disconnected.", "NetworkError");
    }
    const rows = raw.btGattList(this._path);
    const svcRows: { path: string; uuid: string }[] = [];
    const charRows: { path: string; uuid: string; parent: string; flags: string[] }[] = [];
    const descRows: { path: string; uuid: string; parent: string }[] = [];
    for (let i = 0; i < rows.length; i++) {
      const p = rows[i]!.split("\t");
      if (p[0] === "service") {
        svcRows.push({ path: p[1] ?? "", uuid: p[2] ?? "" });
      } else if (p[0] === "char") {
        charRows.push({
          path: p[1] ?? "",
          uuid: p[2] ?? "",
          parent: p[3] ?? "",
          flags: (p[4] ?? "").split(",").filter((s) => s.length > 0),
        });
      } else if (p[0] === "desc") {
        descRows.push({ path: p[1] ?? "", uuid: p[2] ?? "", parent: p[3] ?? "" });
      }
    }
    const filterUuid = service !== undefined ? BluetoothUUID.getService(service) : null;
    const out: BluetoothRemoteGATTService[] = [];
    for (let i = 0; i < svcRows.length; i++) {
      const s = svcRows[i]!;
      if (filterUuid !== null && s.uuid.toLowerCase() !== filterUuid) continue;
      const chars: BluetoothRemoteGATTCharacteristic[] = [];
      const svc = new BluetoothRemoteGATTService(this.device, s.path, s.uuid, chars);
      for (let j = 0; j < charRows.length; j++) {
        const c = charRows[j]!;
        if (c.parent !== s.path) continue;
        const descs: BluetoothRemoteGATTDescriptor[] = [];
        const ch = new BluetoothRemoteGATTCharacteristic(svc, c.path, c.uuid, c.flags, descs);
        for (let k = 0; k < descRows.length; k++) {
          const d = descRows[k]!;
          if (d.parent === c.path) {
            descs.push(new BluetoothRemoteGATTDescriptor(ch, d.path, d.uuid));
          }
        }
        chars.push(ch);
      }
      out.push(svc);
    }
    return out;
  }

  async getPrimaryService(service: BluetoothServiceUUID): Promise<BluetoothRemoteGATTService> {
    const list = await this.getPrimaryServices(service);
    if (list.length === 0) {
      throw new DOMException(`No primary service matching '${String(service)}' found.`, "NotFoundError");
    }
    return list[0]!;
  }
}

export class BluetoothDevice extends EventTarget {
  readonly id: string;
  readonly name: string | undefined;
  readonly gatt: BluetoothRemoteGATTServer;
  private readonly _uuids: string[];

  ongattserverdisconnected: ((ev: Event) => void) | null = null;

  constructor(path: string, address: string, name: string, uuids: string[]) {
    super();
    this.id = address !== "" ? address : path;
    this.name = name !== "" ? name : undefined;
    this._uuids = uuids.map((u) => u.toLowerCase());
    this.gatt = new BluetoothRemoteGATTServer(this, path);
  }

  _hasService(uuid: string): boolean {
    return this._uuids.indexOf(uuid.toLowerCase()) >= 0;
  }
}

function matchesBtFilters(dev: BluetoothDevice, filters: BluetoothLEScanFilter[]): boolean {
  for (let i = 0; i < filters.length; i++) {
    const f = filters[i]!;
    if (f.name !== undefined && dev.name !== f.name) continue;
    if (f.namePrefix !== undefined && (dev.name === undefined || !dev.name.startsWith(f.namePrefix))) continue;
    if (f.services !== undefined) {
      let ok = true;
      for (let j = 0; j < f.services.length; j++) {
        if (!dev._hasService(BluetoothUUID.getService(f.services[j]!))) {
          ok = false;
          break;
        }
      }
      if (!ok) continue;
    }
    return true;
  }
  return false;
}

export class Bluetooth extends EventTarget {
  private _devices = new Map<string, BluetoothDevice>();

  async getAvailability(): Promise<boolean> {
    return raw.btAvailable();
  }

  async getDevices(): Promise<BluetoothDevice[]> {
    const rows = raw.btDevices();
    const out: BluetoothDevice[] = [];
    for (let i = 0; i < rows.length; i++) {
      const p = rows[i]!.split("\t");
      const path = p[0] ?? "";
      if (path === "") continue;
      let dev = this._devices.get(path);
      if (dev === undefined) {
        const uuids = (p[3] ?? "").split(",").filter((s) => s.length > 0);
        dev = new BluetoothDevice(path, p[1] ?? "", p[2] ?? "", uuids);
        this._devices.set(path, dev);
      }
      out.push(dev);
    }
    return out;
  }

  async requestDevice(options: RequestDeviceOptions = {}): Promise<BluetoothDevice> {
    const acceptAll = options.acceptAllDevices === true;
    const filters = options.filters;
    if (!acceptAll && (filters === undefined || filters.length === 0)) {
      throw new TypeError("Failed to execute 'requestDevice' on 'Bluetooth': Either 'filters' or 'acceptAllDevices: true' must be specified.");
    }
    const check = async (): Promise<BluetoothDevice | null> => {
      const all = await this.getDevices();
      for (let i = 0; i < all.length; i++) {
        if (acceptAll || (filters !== undefined && matchesBtFilters(all[i]!, filters))) {
          return all[i]!;
        }
      }
      return null;
    };
    const immediate = await check();
    if (immediate !== null) return immediate;
    // Trigger active BlueZ LE discovery briefly if no cached match was found
    if (raw.btDiscover(true)) {
      try {
        await new Promise<void>((r) => setTimeout(r, 400));
        const discovered = await check();
        if (discovered !== null) return discovered;
      } finally {
        raw.btDiscover(false);
      }
    }
    throw new DOMException("No matching Bluetooth device found.", "NotFoundError");
  }
}

export const bluetooth = new Bluetooth();
