import { strictEqual } from "node:assert";
import {
  createSerialLoopback,
  MIDIStreamParser,
  parseHIDReportDescriptor,
  BluetoothUUID,
} from "tsllvm:hardware";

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
  const payload = new TextEncoder().encode("hello-webserial-tsllvm!");
  await writer.write(payload);
  writer.releaseLock();

  const received: number[] = [];
  while (received.length < payload.byteLength) {
    const res = await reader.read();
    if (res.done || res.value === undefined) break;
    for (let i = 0; i < res.value.byteLength; i++) received.push(res.value[i]!);
  }
  reader.releaseLock();
  strictEqual(new TextDecoder().decode(new Uint8Array(received)), "hello-webserial-tsllvm!");

  await slave.setSignals({ dataTerminalReady: true, requestToSend: true });
  const sigs = await slave.getSignals();
  strictEqual(typeof sigs.clearToSend, "boolean");
  await slave.close();
  await master.close();
  strictEqual(slave.connected, false);

  // 2. WebMIDI: requestMIDIAccess + Running Status + Real-Time + SysEx parser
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

  // 3. WebHID: device enumeration + standard USB Mouse HID Report Descriptor parser
  const hidDevices = await navigator.hid.getDevices();
  strictEqual(Array.isArray(hidDevices), true);
  const mouseDesc = new Uint8Array([
    0x05, 0x01, // Usage Page (Generic Desktop)
    0x09, 0x02, // Usage (Mouse)
    0xa1, 0x01, // Collection (Application)
    0x09, 0x01, //   Usage (Pointer)
    0xa1, 0x00, //   Collection (Physical)
    0x05, 0x09, //     Usage Page (Button)
    0x19, 0x01, //     Usage Minimum (1)
    0x29, 0x03, //     Usage Maximum (3)
    0x15, 0x00, //     Logical Minimum (0)
    0x25, 0x01, //     Logical Maximum (1)
    0x95, 0x03, //     Report Count (3)
    0x75, 0x01, //     Report Size (1)
    0x81, 0x02, //     Input (Data, Var, Abs)
    0xc0,       //   End Collection
    0xc0,       // End Collection
  ]);
  const cols = parseHIDReportDescriptor(mouseDesc);
  strictEqual(cols.length, 1);
  strictEqual(cols[0]!.usagePage, 1);
  strictEqual(cols[0]!.usage, 2);
  strictEqual(cols[0]!.children.length, 1);
  strictEqual(cols[0]!.children[0]!.inputReports.length, 1);
  strictEqual(cols[0]!.children[0]!.inputReports[0]!.items[0]!.reportCount, 3);

  // 4. WebUSB: libusb enumeration
  const usbDevices = await navigator.usb.getDevices();
  strictEqual(Array.isArray(usbDevices), true);

  // 5. Web Bluetooth: BlueZ availability + GATT UUID canonicalization
  const btAvail = await navigator.bluetooth.getAvailability();
  strictEqual(typeof btAvail, "boolean");
  strictEqual(BluetoothUUID.getService("battery_service"), "0000180f-0000-1000-8000-00805f9b34fb");
  strictEqual(BluetoothUUID.getCharacteristic("battery_level"), "00002a19-0000-1000-8000-00805f9b34fb");
  strictEqual(BluetoothUUID.canonicalUUID(0x180d), "0000180d-0000-1000-8000-00805f9b34fb");

  console.log("web hardware apis: ok");
}

await main();
