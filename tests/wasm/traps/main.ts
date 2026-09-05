// A wasm trap is an exception, not an abort.
//
// `unreachable`, an access outside the memory, a division by zero and a
// conversion a target cannot hold are all `WebAssembly.RuntimeError` in
// JavaScript, and an ordinary `try` takes one. Here they go through the same
// unwinder a `throw` written in TypeScript does, so a frame between the trap
// and the `catch` releases what it was holding on the way past.
//
// bun-diverges: bun does not implement the WebAssembly ESM integration, and
// writes its own words for every trap where node writes the specification's.
import * as m from "./traps.wasm";

function caught(label: string, f: () => void): void {
  try {
    f();
    console.log(`${label}: no trap`);
  } catch (e) {
    const err = e as Error;
    console.log(`${label}: ${err.name}: ${err.message}`);
  }
}

caught("unreachable", () => { m.boom(); });
caught("divide by zero", () => { m.divide(0); });
caught("divide overflow", () => { m.divide2(-2147483648, -1); });
caught("out of bounds", () => { m.peek(1 << 20); });
caught("just inside", () => { console.log(`peek ${String(m.peek(65532))}`); });
caught("one past", () => { m.peek(65533); });
caught("NaN to int", () => { m.toInt(NaN); });
caught("huge to int", () => { m.toInt(1e30); });
caught("edge to int", () => { console.log(`toInt ${String(m.toInt(-2147483648.5))}`); });
caught("table out of range", () => { m.via(5); });
caught("table hole", () => { m.via(1); });

// A trap leaves nothing behind: the module keeps working afterwards.
console.log(`still here ${String(m.divide(4))}`);
