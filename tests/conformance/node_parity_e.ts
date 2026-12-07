// Wave E: `node:buffer` & `node:perf_hooks` parity conformance test.
import * as bufMod from "node:buffer";
import * as perfHooks from "node:perf_hooks";

// 1. node:buffer constants, atob/btoa, transcode, Buffer.of, Buffer.poolSize
console.log("buf consts:",
  bufMod.INSPECT_MAX_BYTES,
  bufMod.constants.MAX_LENGTH,
  bufMod.constants.MAX_STRING_LENGTH,
  Buffer.poolSize,
  bufMod.btoa("hello"),
  bufMod.atob("aGVsbG8="),
);
const ofBuf = Buffer.of(0x41, 0x42, 0x43);
console.log("Buffer.of:", ofBuf.toString("utf8"), ofBuf.toLocaleString(), ofBuf.offset, ofBuf.parent.byteLength >= 3);

// 2. Buffer lowercase Uint aliases & variable-width 1..6 byte BE/LE
const b = Buffer.alloc(16);
b.writeUint8(0xAB, 0);
b.writeUint16BE(0x1234, 1);
b.writeUint16LE(0x5678, 3);
b.writeUint32BE(0x11223344, 5);
b.writeUint32LE(0x55667788, 9);
console.log("uints:",
  b.readUint8(0),
  b.readUint16BE(1),
  b.readUint16LE(3),
  b.readUint32BE(5),
  b.readUint32LE(9),
);
const b64 = Buffer.alloc(16);
b64.writeBigUint64BE(0x0102030405060708n, 0);
b64.writeBigUint64LE(0x0807060504030201n, 8);
console.log("biguint64:", b64.readBigUint64BE(0), b64.readBigUint64LE(8));

const bvar = Buffer.alloc(8);
bvar.writeUIntBE(0x123456, 0, 3);
bvar.writeUIntLE(0x123456, 3, 3);
console.log("var uint:", bvar.readUIntBE(0, 3), bvar.readUIntLE(3, 3), bvar.readUintBE(0, 3), bvar.readUintLE(3, 3));
bvar.writeIntBE(-12345, 0, 3);
bvar.writeIntLE(-12345, 3, 3);
console.log("var int:", bvar.readIntBE(0, 3), bvar.readIntLE(3, 3));

// 3. Buffer encoding slice/write helpers & transcode
const sb = Buffer.alloc(16);
const nw = sb.utf8Write("hello", 0, 5);
console.log("slices:", nw, sb.utf8Slice(0, 5), sb.hexSlice(0, 5), sb.base64Slice(0, 5), sb.asciiSlice(0, 5));
const tc = bufMod.transcode(Buffer.from("café", "utf8"), "utf8", "latin1");
console.log("transcode:", tc.length, tc[3]);

// 4. node:perf_hooks classes, constants, eventLoopUtilization, timerify
console.log("perf consts:",
  perfHooks.constants.NODE_PERFORMANCE_GC_MAJOR,
  perfHooks.constants.NODE_PERFORMANCE_GC_MINOR,
  perfHooks.constants.NODE_PERFORMANCE_GC_FLAGS_FORCED,
);
const elu = perfHooks.eventLoopUtilization();
console.log("elu:", typeof elu.idle, typeof elu.active, typeof elu.utilization);
const timed = perfHooks.timerify((x: number) => x * 3);
console.log("timerify:", timed(14));
const mark = new perfHooks.PerformanceMark("m1");
console.log("mark:", mark.name, mark.entryType, mark.duration);
