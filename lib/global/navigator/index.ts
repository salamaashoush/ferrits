// `navigator`, which node has with five members of its own and which a page
// has with two more that this runtime answers: the WebGPU entry point and the
// gamepads. One object for all of it, as a page has, where it used to be a
// WebGPU object that answered nothing node answers.
//
// Each member is a getter or a method, so a program reads only what it names
// and links only that: `navigator.language` brings nothing of WebGPU with it,
// and the gamepad subsystem, which costs more to start than a window does, is
// started by the first `getGamepads()` and not before.

import { availableParallelism } from "node:os";
import { locks, Lock, LockManager, type LockOptions, type LockInfo, type LockManagerSnapshot, type LockGrantedCallback, type LockMode } from "../locks.ts";
import { gpu, type GPU } from "ferrits:webgpu";
import { mediaDevices, type MediaDevices } from "ferrits:media/stream";
import { serial, type Serial } from "ferrits:hardware/serial";
import { requestMIDIAccess, type MIDIAccess, type MIDIOptions } from "ferrits:hardware/midi";
import { hid, type HID } from "ferrits:hardware/hid";
import { usb, type USB } from "ferrits:hardware/usb";
import { bluetooth, type Bluetooth } from "ferrits:hardware/bluetooth";
import {
  getGamepads,
  Gamepad,
  GamepadButton,
  GamepadEvent,
  GamepadHapticActuator,
} from "ferrits:window/gamepad";

export { Gamepad, GamepadButton, GamepadEvent, GamepadHapticActuator, Lock, LockManager };
export type { LockOptions, LockInfo, LockManagerSnapshot, LockGrantedCallback, LockMode };

// What node derives from ICU's default locale, which on Linux is the locale
// the environment names: `LC_ALL`, then `LC_MESSAGES`, then `LANG`, as
// `de_DE.UTF-8` becoming `de-DE`. The C locale is ICU's `en_US_POSIX`, which
// node reports as `en-US`.
function defaultLanguage(): string {
  const env = process.env;
  const raw = env.LC_ALL || env.LC_MESSAGES || env.LANG || "";
  const tag = raw.split(".")[0]?.split("@")[0] ?? "";
  if (tag === "" || tag === "C" || tag === "POSIX") return "en-US";
  return tag.replace("_", "-");
}

// Node's own table, `getNavigatorPlatform` in `lib/internal/navigator.js`.
function platformOf(): string {
  const platform = process.platform;
  const arch = process.arch;
  if (platform === "darwin") return "MacIntel";
  if (platform === "win32") return "Win32";
  if (platform === "linux") {
    if (arch === "ia32") return "Linux i686";
    if (arch === "x64") return "Linux x86_64";
    return `Linux ${arch}`;
  }
  return `${platform.charAt(0).toUpperCase()}${platform.slice(1)} ${arch}`;
}

export class Navigator {
  get hardwareConcurrency(): number { return availableParallelism(); }
  get language(): string { return defaultLanguage(); }
  get languages(): string[] { return [defaultLanguage()]; }
  get platform(): string { return platformOf(); }
  // This runtime's own name, as `process.version` is its own version and as
  // bun and deno name themselves here; node's is `Node.js/26`.
  get userAgent(): string { return `ferrits/${process.version.slice(1)}`; }
  get gpu(): GPU { return gpu; }
  get mediaDevices(): MediaDevices { return mediaDevices; }
  get serial(): Serial { return serial; }
  get hid(): HID { return hid; }
  get usb(): USB { return usb; }
  get bluetooth(): Bluetooth { return bluetooth; }
  get locks(): LockManager { return locks; }
  requestMIDIAccess(options?: MIDIOptions): Promise<MIDIAccess> { return requestMIDIAccess(options); }
  getGamepads(): (Gamepad | null)[] { return getGamepads(); }
}

export const navigator = new Navigator();
