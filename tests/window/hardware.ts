import { strictEqual } from "node:assert";
import {
  createSerialLoopback,
  MIDIStreamParser,
  validateMIDISend,
  parseHIDReportDescriptor,
  BluetoothUUID,
} from "ferrits:hardware";

async function main(): Promise<void> {
  // 1. WebSerial: real POSIX PTY loopback over ReadableStream / WritableStream + signals
  const serialPorts = await navigator.serial.getPorts();
  strictEqual(Array.isArray(serialPorts), true);

  const [master, slave] = createSerialLoopback();
  await master.open({ baudRate: 115200, dataBits: 8, stopBits: 1, parity: "none" });
  await slave.open({ baudRate: 115200, dataBits: 8, stopBits: 1, parity: "none" });
  strictEqual(master.connected, true);
  strictEqual(slave.connected, true);

  const writer = master.writable!.getWriter();
  const reader = slave.readable!.getReader();
  const payload = new TextEncoder().encode("hello-webserial-ferrits!");
  await writer.write(payload);
  writer.releaseLock();

  const received: number[] = [];
  while (received.length < payload.byteLength) {
    const res = await reader.read();
    if (res.done || res.value === undefined) break;
    for (let i = 0; i < res.value.byteLength; i++) received.push(res.value[i]!);
  }
  reader.releaseLock();
  strictEqual(new TextDecoder().decode(new Uint8Array(received)), "hello-webserial-ferrits!");

  await slave.setSignals({ dataTerminalReady: true, requestToSend: true });
  const sigs = await slave.getSignals();
  strictEqual(typeof sigs.clearToSend, "boolean");

  // W3C WebSerial: close() must reject while readable or writable is locked
  const lockedReader = slave.readable!.getReader();
  let closeLockedRejected = false;
  try {
    await slave.close();
  } catch (e) {
    closeLockedRejected = e instanceof TypeError;
  }
  strictEqual(closeLockedRejected, true);
  lockedReader.releaseLock();

  await slave.close();
  await master.close();
  strictEqual(slave.connected, false);

  // Arbitrary non-POSIX baud rate (Linux TCSETS2 / BOTHER: 250000 baud)
  const [m2, s2] = createSerialLoopback();
  await m2.open({ baudRate: 250000, dataBits: 8, stopBits: 1, parity: "none" });
  await s2.open({ baudRate: 250000, dataBits: 8, stopBits: 1, parity: "none" });
  const w2 = m2.writable!.getWriter();
  const r2 = s2.readable!.getReader();
  await w2.write(new Uint8Array([0x41, 0x42, 0x43]));
  w2.releaseLock();
  const rx2: number[] = [];
  while (rx2.length < 3) {
    const chunk = await r2.read();
    if (chunk.done || chunk.value === undefined) break;
    for (let i = 0; i < chunk.value.byteLength; i++) rx2.push(chunk.value[i]!);
  }
  r2.releaseLock();
  strictEqual(rx2.join(","), "65,66,67");
  await s2.close();
  await m2.close();

  // 2. WebMIDI: requestMIDIAccess + Running Status + Real-Time + SysEx parser + send validation
  const midiAccess = await navigator.requestMIDIAccess({ sysex: true });
  strictEqual(midiAccess.sysexEnabled, true);
  const packets: Uint8Array[] = [];
  const parser = new MIDIStreamParser();
  // Note On (0x90 0x3C 0x64), interleaved Timing Clock (0xF8), running status Note On (0x40 0x50), SysEx
  parser.feed(new Uint8Array([0x90, 0x3c, 0xf8, 0x64, 0x40, 0x50, 0xf0, 0x7e, 0x01, 0xf7]), true, (p) => {
    packets.push(p);
  });
  strictEqual(packets.length, 4);
  strictEqual(packets[0]![0], 0xf8); // Real-time clock emitted immediately
  strictEqual(packets[1]![0], 0x90);
  strictEqual(packets[1]![1], 0x3c);
  strictEqual(packets[1]![2], 0x64);
  strictEqual(packets[2]![0], 0x90); // Running status preserved!
  strictEqual(packets[2]![1], 0x40);
  strictEqual(packets[2]![2], 0x50);
  strictEqual(packets[3]![0], 0xf0); // SysEx framed cleanly
  strictEqual(packets[3]![3], 0xf7);

  // W3C MIDIOutput.send validation
  validateMIDISend(new Uint8Array([0x90, 0x3c, 0x64, 0xf8]), false);
  validateMIDISend(new Uint8Array([0xf0, 0x7e, 0x01, 0xf7]), true);
  const expectSendError = (bytes: number[], sysex: boolean): boolean => {
    try {
      validateMIDISend(new Uint8Array(bytes), sysex);
      return false;
    } catch {
      return true;
    }
  };
  strictEqual(expectSendError([0x3c, 0x64], true), true);       // running status disallowed in send()
  strictEqual(expectSendError([0x90, 0x3c], true), true);       // truncated Note On
  strictEqual(expectSendError([0x90, 0x80, 0x40], true), true); // data byte >= 0x80
  strictEqual(expectSendError([0xf0, 0x7e, 0x01], true), true); // unclosed SysEx
  strictEqual(expectSendError([0xf0, 0x7e, 0xf7], false), true);// SysEx without permission

  // 3. WebHID: device enumeration + HID Report Descriptor parser with Push/Pop global stack
  const hidDevices = await navigator.hid.getDevices();
  strictEqual(Array.isArray(hidDevices), true);
  const mouseDesc = new Uint8Array([
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x02, // Usage (Mouse)
    0xa1, 0x01, // Collection (Application)
    0x09, 0x01, //   Usage (Pointer)
    0xa1, 0x00, //   Collection (Physical)
    0x75, 0x08, //     Report Size (8)
    0x95, 0x02, //     Report Count (2)
    0xa4,       //     Push (save Usage Page=1, Size=8, Count=2)
    0x05, 0x09, //     Usage Page (Button)
    0x19, 0x01, //     Usage Minimum (1)
    0x29, 0x03, //     Usage Maximum (3)
    0x15, 0x00, //     Logical Minimum (0)
    0x25, 0x01, //     Logical Maximum (1)
    0x95, 0x03, //     Report Count (3)
    0x75, 0x01, //     Report Size (1)
    0x81, 0x02, //     Input (Data, Var, Abs)
    0xb4,       //     Pop (restore Usage Page=1, Size=8, Count=2)
    0x09, 0x30, //     Usage (X)
    0x09, 0x31, //     Usage (Y)
    0x81, 0x06, //     Input (Data, Var, Rel)
    0xc0,       //   End Collection
    0xc0,       // End Collection
  ]);
  const cols = parseHIDReportDescriptor(mouseDesc);
  strictEqual(cols.length, 1);
  strictEqual(cols[0]!.usagePage, 1);
  strictEqual(cols[0]!.usage, 2);
  strictEqual(cols[0]!.children.length, 1);
  const items = cols[0]!.children[0]!.inputReports[0]!.items;
  strictEqual(items.length, 2);
  strictEqual(items[0]!.reportCount, 3);
  strictEqual(items[0]!.reportSize, 1);
  // Second item must have restored Size=8, Count=2 from Push/Pop stack!
  strictEqual(items[1]!.reportCount, 2);
  strictEqual(items[1]!.reportSize, 8);
  strictEqual(items[1]!.isAbsolute, false);

  // 4. WebUSB: libusb enumeration + configuration/interface/endpoint descriptors
  const usbDevices = await navigator.usb.getDevices();
  strictEqual(Array.isArray(usbDevices), true);
  for (let i = 0; i < usbDevices.length; i++) {
    const dev = usbDevices[i]!;
    strictEqual(Array.isArray(dev.configurations), true);
    if (dev.configurations.length > 0) {
      strictEqual(Array.isArray(dev.configurations[0]!.interfaces), true);
    }
  }

  // 5. Web Bluetooth: BlueZ availability + GATT service/characteristic/descriptor UUIDs
  const btAvail = await navigator.bluetooth.getAvailability();
  strictEqual(typeof btAvail, "boolean");
  strictEqual(BluetoothUUID.getService("battery_service"), "0000180f-0000-1000-8000-00805f9b34fb");
  strictEqual(BluetoothUUID.getCharacteristic("battery_level"), "00002a19-0000-1000-8000-00805f9b34fb");
  strictEqual(BluetoothUUID.getDescriptor("gatt.client_characteristic_configuration"), "00002902-0000-1000-8000-00805f9b34fb");
  strictEqual(BluetoothUUID.canonicalUUID(0x180d), "0000180d-0000-1000-8000-00805f9b34fb");

  console.log("web hardware apis: ok");
}

await main();
