// W3C Web MIDI API (`navigator.requestMIDIAccess`, `MIDIAccess`, `MIDIInput`,
// `MIDIOutput`, `MIDIMessageEvent`, `MIDIConnectionEvent`) over ALSA RawMIDI
// primitives in `runtime/hardware.c` + pure-TS MIDI message framing.

import * as raw from "ferrits:hardware/raw";

export type MIDIPortType = "input" | "output";
export type MIDIPortDeviceState = "disconnected" | "connected";
export type MIDIPortConnectionState = "open" | "closed" | "pending";

export interface MIDIOptions {
  sysex?: boolean;
  software?: boolean;
}

export interface MIDIMessageEventInit {
  bubbles?: boolean;
  cancelable?: boolean;
  composed?: boolean;
  data?: Uint8Array | null;
}

export class MIDIMessageEvent extends Event {
  readonly data: Uint8Array | null;

  constructor(type: string, init: MIDIMessageEventInit = {}) {
    super(type, { bubbles: init.bubbles, cancelable: init.cancelable, composed: init.composed });
    this.data = init.data ?? null;
  }
}

export interface MIDIConnectionEventInit {
  bubbles?: boolean;
  cancelable?: boolean;
  composed?: boolean;
  port?: MIDIPort | null;
}

export class MIDIConnectionEvent extends Event {
  readonly port: MIDIPort | null;

  constructor(type: string, init: MIDIConnectionEventInit = {}) {
    super(type, { bubbles: init.bubbles, cancelable: init.cancelable, composed: init.composed });
    this.port = init.port ?? null;
  }
}

/// Parses raw MIDI 1.0 byte streams (handling Running Status, Real-Time
/// messages interleaved anywhere, and SysEx `0xF0..0xF7`) into discrete packets.
export class MIDIStreamParser {
  private runningStatus = 0;
  private expectedLen = 0;
  private buf: number[] = [];
  private inSysex = false;
  private sysexBuf: number[] = [];

  feed(bytes: Uint8Array, sysexAllowed: boolean, onPacket: (msg: Uint8Array) => void): void {
    for (let i = 0; i < bytes.byteLength; i++) {
      const b = bytes[i]!;
      // System Real-Time messages (0xF8..0xFF) are single-byte and never alter running status
      if (b >= 0xf8) {
        onPacket(new Uint8Array([b]));
        continue;
      }
      if (b === 0xf0) {
        this.inSysex = true;
        this.sysexBuf = [0xf0];
        this.runningStatus = 0;
        this.buf = [];
        this.expectedLen = 0;
        continue;
      }
      if (b === 0xf7) {
        if (this.inSysex) {
          this.sysexBuf.push(0xf7);
          if (sysexAllowed) onPacket(new Uint8Array(this.sysexBuf));
          this.inSysex = false;
          this.sysexBuf = [];
        }
        continue;
      }
      if (this.inSysex) {
        if ((b & 0x80) !== 0) {
          // Unexpected status byte aborts incomplete SysEx
          this.inSysex = false;
          this.sysexBuf = [];
        } else {
          this.sysexBuf.push(b);
          continue;
        }
      }
      if ((b & 0x80) !== 0) {
        if (b < 0xf0) this.runningStatus = b;
        else this.runningStatus = 0;
        this.buf = [b];
        this.expectedLen = midiMessageLength(b);
        if (this.expectedLen === 1) {
          onPacket(new Uint8Array(this.buf));
          this.buf = [];
          this.expectedLen = 0;
        }
      } else {
        if (this.buf.length === 0) {
          if (this.runningStatus === 0) continue;
          this.buf = [this.runningStatus];
          this.expectedLen = midiMessageLength(this.runningStatus);
        }
        this.buf.push(b);
        if (this.buf.length >= this.expectedLen) {
          onPacket(new Uint8Array(this.buf));
          this.buf = [];
        }
      }
    }
  }
}

function midiMessageLength(status: number): number {
  const high = status & 0xf0;
  if (high === 0xc0 || high === 0xd0) return 2;
  if (high === 0x80 || high === 0x90 || high === 0xa0 || high === 0xb0 || high === 0xe0) return 3;
  if (status === 0xf1 || status === 0xf3) return 2;
  if (status === 0xf2) return 3;
  return 1;
}

export class MIDIPort extends EventTarget {
  readonly id: string;
  readonly manufacturer: string | null;
  readonly name: string | null;
  readonly type: MIDIPortType;
  readonly version: string | null;
  protected _state: MIDIPortDeviceState = "connected";
  protected _connection: MIDIPortConnectionState = "closed";
  protected _handle: MediaValue | null = null;

  onstatechange: ((ev: MIDIConnectionEvent) => void) | null = null;

  constructor(id: string, type: MIDIPortType, name: string | null, manufacturer: string | null = null, version: string | null = "1.0") {
    super();
    this.id = id;
    this.type = type;
    this.name = name;
    this.manufacturer = manufacturer;
    this.version = version;
  }

  get state(): MIDIPortDeviceState { return this._state; }
  get connection(): MIDIPortConnectionState { return this._connection; }

  async open(): Promise<MIDIPort> {
    if (this._connection === "open") return this;
    const h = raw.midiOpen(this.id, this.type === "output");
    if (h === null) {
      throw new DOMException(`Failed to open MIDI port '${this.id}'`, "InvalidAccessError");
    }
    this._handle = h;
    this._connection = "open";
    this._onOpened();
    const ev = new MIDIConnectionEvent("statechange", { port: this });
    if (this.onstatechange !== null) this.onstatechange(ev);
    this.dispatchEvent(ev);
    return this;
  }

  async close(): Promise<MIDIPort> {
    if (this._connection === "closed") return this;
    this._onClosing();
    const h = this._handle;
    this._handle = null;
    this._connection = "closed";
    if (h !== null) raw.midiClose(h);
    const ev = new MIDIConnectionEvent("statechange", { port: this });
    if (this.onstatechange !== null) this.onstatechange(ev);
    this.dispatchEvent(ev);
    return this;
  }

  protected _onOpened(): void {}
  protected _onClosing(): void {}
}

export class MIDIInput extends MIDIPort {
  private readonly _sysex: boolean;
  private readonly _parser = new MIDIStreamParser();
  private _timer: ReturnType<typeof setInterval> | null = null;
  private _onmidimessage: ((ev: MIDIMessageEvent) => void) | null = null;

  constructor(id: string, name: string | null, manufacturer: string | null, sysex: boolean) {
    super(id, "input", name, manufacturer);
    this._sysex = sysex;
  }

  get onmidimessage(): ((ev: MIDIMessageEvent) => void) | null { return this._onmidimessage; }
  set onmidimessage(handler: ((ev: MIDIMessageEvent) => void) | null) {
    this._onmidimessage = handler;
    if (handler !== null && this._connection === "closed") {
      void this.open();
    }
  }

  protected override _onOpened(): void {
    const scratch = new Uint8Array(1024);
    this._timer = setInterval(() => {
      const h = this._handle;
      if (h === null) return;
      const n = raw.midiRead(h, scratch);
      if (n > 0) {
        this._parser.feed(scratch.subarray(0, n), this._sysex, (msg) => {
          const ev = new MIDIMessageEvent("midimessage", { data: msg });
          if (this._onmidimessage !== null) this._onmidimessage(ev);
          this.dispatchEvent(ev);
        });
      }
    }, 2);
  }

  protected override _onClosing(): void {
    if (this._timer !== null) {
      clearInterval(this._timer);
      this._timer = null;
    }
  }
}

export function validateMIDISend(bytes: Uint8Array, sysexAllowed: boolean): void {
  let i = 0;
  while (i < bytes.byteLength) {
    const status = bytes[i]!;
    if (status < 0x80) {
      throw new TypeError(`Running status is not allowed in MIDIOutput.send (byte 0x${status.toString(16)} at index ${i}).`);
    }
    if (status >= 0xf8) {
      i += 1;
      continue;
    }
    if (status === 0xf0) {
      if (!sysexAllowed) {
        throw new DOMException("System exclusive messages are not permitted.", "InvalidAccessError");
      }
      i += 1;
      let closed = false;
      while (i < bytes.byteLength) {
        const b = bytes[i++]!;
        if (b === 0xf7) {
          closed = true;
          break;
        }
        if (b >= 0x80 && b < 0xf8) {
          throw new TypeError(`Unexpected status byte 0x${b.toString(16)} inside SysEx message.`);
        }
      }
      if (!closed) {
        throw new TypeError("SysEx message is missing terminating 0xF7 byte.");
      }
      continue;
    }
    if (status === 0xf7) {
      throw new TypeError("Unexpected SysEx end byte 0xF7 without matching 0xF0.");
    }
    const len = midiMessageLength(status);
    if (i + len > bytes.byteLength) {
      throw new TypeError(`Incomplete MIDI message for status 0x${status.toString(16)} (expected ${len} bytes).`);
    }
    for (let k = 1; k < len; k++) {
      const d = bytes[i + k]!;
      if (d >= 0x80) {
        throw new TypeError(`MIDI data byte 0x${d.toString(16)} out of range [0x00, 0x7F].`);
      }
    }
    i += len;
  }
}

export class MIDIOutput extends MIDIPort {
  private readonly _sysex: boolean;
  private _scheduled: ReturnType<typeof setTimeout>[] = [];

  constructor(id: string, name: string | null, manufacturer: string | null, sysex: boolean) {
    super(id, "output", name, manufacturer);
    this._sysex = sysex;
  }

  send(data: number[] | Uint8Array, timestamp?: number): void {
    const bytes = data instanceof Uint8Array ? data : new Uint8Array(data);
    if (bytes.byteLength === 0) return;
    validateMIDISend(bytes, this._sysex);
    const doSend = (): void => {
      if (this._handle === null) {
        const h = raw.midiOpen(this.id, true);
        if (h === null) return;
        this._handle = h;
        this._connection = "open";
      }
      raw.midiWrite(this._handle, bytes);
    };
    if (timestamp !== undefined && Number.isFinite(timestamp)) {
      const delay = timestamp - performance.now();
      if (delay > 1) {
        const id = setTimeout(doSend, Math.round(delay));
        this._scheduled.push(id);
        return;
      }
    }
    doSend();
  }

  clear(): void {
    for (let i = 0; i < this._scheduled.length; i++) {
      clearTimeout(this._scheduled[i]!);
    }
    this._scheduled = [];
  }

  protected override _onClosing(): void {
    this.clear();
  }
}

export class MIDIAccess extends EventTarget {
  readonly inputs = new Map<string, MIDIInput>();
  readonly outputs = new Map<string, MIDIOutput>();
  readonly sysexEnabled: boolean;

  onstatechange: ((ev: MIDIConnectionEvent) => void) | null = null;

  constructor(sysex: boolean) {
    super();
    this.sysexEnabled = sysex;
    const rows = raw.midiList();
    for (let i = 0; i < rows.length; i++) {
      const parts = rows[i]!.split("\t");
      const dir = parts[0] ?? "";
      const id = parts[1] ?? "";
      const name = parts[2] ?? "";
      const mfg = parts[3] ?? null;
      if (id === "") continue;
      if (dir === "input") {
        this.inputs.set(id, new MIDIInput(id, name, mfg, sysex));
      } else if (dir === "output") {
        this.outputs.set(id, new MIDIOutput(id, name, mfg, sysex));
      }
    }
  }
}

export async function requestMIDIAccess(options: MIDIOptions = {}): Promise<MIDIAccess> {
  return new MIDIAccess(options.sysex === true);
}
