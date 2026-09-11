// engine-lacks: browser a thread to wait on, `Atomics.wait` being a wait a page cannot make
// `SharedArrayBuffer` and `Atomics` on one thread, where every answer is
// decided by the specification rather than by a schedule.
//
// The threaded half is `tests/modules/shared`, which is the same operations
// with a second thread behind them. What is here is the arithmetic: the six
// read-modify-writes, the two that do not read, the compare-and-swap and what
// each of them answers, at every width `Atomics` takes.
const sab = new SharedArrayBuffer(64);
console.log("byteLength", sab.byteLength, "maxByteLength", sab.maxByteLength, "growable", sab.growable);
console.log("slice", sab.slice(8, 24).byteLength);

const i32 = new Int32Array(sab);
console.log("load", Atomics.load(i32, 0));
console.log("store", Atomics.store(i32, 0, 5), i32[0]);
console.log("add", Atomics.add(i32, 0, 3), i32[0]);
console.log("sub", Atomics.sub(i32, 0, 1), i32[0]);
console.log("and", Atomics.and(i32, 0, 6), i32[0]);
console.log("or", Atomics.or(i32, 0, 9), i32[0]);
console.log("xor", Atomics.xor(i32, 0, 3), i32[0]);
console.log("exchange", Atomics.exchange(i32, 0, 40), i32[0]);
console.log("cas hit", Atomics.compareExchange(i32, 0, 40, 41), i32[0]);
console.log("cas miss", Atomics.compareExchange(i32, 0, 40, 42), i32[0]);

// Every width wraps the way a plain store at that width wraps, which is what
// makes the answer the same in every engine.
const i8 = new Int8Array(sab, 8, 4);
console.log("i8", Atomics.store(i8, 0, 200), Atomics.add(i8, 0, 100));
const u8 = new Uint8Array(sab, 12, 4);
console.log("u8", Atomics.store(u8, 0, 200), Atomics.add(u8, 0, 100));
const i16 = new Int16Array(sab, 16, 4);
console.log("i16", Atomics.store(i16, 0, 40000), Atomics.sub(i16, 0, 1));
const u16 = new Uint16Array(sab, 24, 4);
console.log("u16", Atomics.store(u16, 0, -1), Atomics.exchange(u16, 0, 7));
const u32 = new Uint32Array(sab, 32, 4);
console.log("u32", Atomics.store(u32, 0, -2), Atomics.or(u32, 0, 1));

// A `number` that is not an integer, and the two that are not numbers at all.
console.log("fraction", Atomics.store(i32, 0, 7.9), i32[0]);
console.log("nan", Atomics.store(i32, 0, NaN), i32[0]);
console.log("inf", Atomics.store(i32, 0, Infinity), i32[0]);

console.log("lockFree", Atomics.isLockFree(1), Atomics.isLockFree(2),
            Atomics.isLockFree(4), Atomics.isLockFree(8), Atomics.isLockFree(3));

// An ordinary buffer, which the standard has allowed since ES2020: what an
// atomic operation is on one thread is a load and a store nobody could have
// seen part-way through, shared or not.
const plain = new Int32Array(4);
console.log("plain", Atomics.add(plain, 1, 12), plain[1]);

// Nothing to wait for and nobody to wake, which is the whole of what one
// thread can say about the parking pair.
Atomics.store(i32, 0, 3);
console.log("wait not-equal", Atomics.wait(i32, 0, 99, 10));
console.log("wait timed-out", Atomics.wait(i32, 0, 3, 10));
console.log("notify", Atomics.notify(i32, 0), Atomics.notify(i32, 0, 5));

// A hint to the processor, which needs no memory at all.
Atomics.pause();
Atomics.pause(4);
console.log("done");
