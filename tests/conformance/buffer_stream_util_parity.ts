// Wave 5C conformance: Buffer.prototype.toJSON, ReadableStream.prototype.values,
// WritableStreamDefaultController.prototype.signal, and util.markPromiseAsHandled.

import * as util from "node:util";

// 1. Buffer.prototype.toJSON
const b1 = Buffer.from([1, 2, 127, 255]);
const j1 = b1.toJSON();
console.log("buf json:", j1.type, j1.data.join(","), Object.keys(j1).join(","));
console.log("buf stringify:", JSON.stringify(j1), JSON.stringify(b1));

const bEmpty = Buffer.alloc(0);
const jEmpty = bEmpty.toJSON();
console.log("buf empty:", jEmpty.type, jEmpty.data.length, JSON.stringify(jEmpty));

async function main() {
  // 2. ReadableStream.prototype.values
  const rs = new ReadableStream<string>({
    start(c) {
      c.enqueue("alpha");
      c.enqueue("beta");
      c.enqueue("gamma");
      c.close();
    },
  });
  const got: string[] = [];
  for await (const chunk of rs.values()) {
    got.push(chunk);
  }
  console.log("values for-await:", got.join(","));

  // Manual .next() on values() iterator with Uint8Array chunks
  const rs2 = new ReadableStream<Uint8Array>({
    start(c) {
      c.enqueue(new Uint8Array([10, 11]));
      c.enqueue(new Uint8Array([20]));
      c.close();
    },
  });
  const it = rs2.values();
  const s1 = await it.next();
  const s2 = await it.next();
  const s3 = await it.next();
  console.log("values next:", s1.value?.join(","), s1.done, s2.value?.join(","), s2.done, s3.done);

  // 3. WritableStreamDefaultController.prototype.signal
  let sig: AbortSignal | undefined;
  let fired = 0;
  const ws = new WritableStream<string>({
    start(c) {
      sig = c.signal;
      sig.addEventListener("abort", () => {
        fired++;
      });
    },
  });
  console.log("signal before:", sig !== undefined, sig!.aborted, fired);
  await ws.abort();
  console.log("signal after:", sig!.aborted, fired, sig!.reason !== undefined);

  // Already-errored controller.signal
  let sig2: AbortSignal | undefined;
  const ws2 = new WritableStream<string>({
    start(c) {
      c.error(new Error("fail-early"));
      sig2 = c.signal;
    },
  });
  console.log("signal late:", sig2!.aborted);
  try {
    await ws2.close();
  } catch {
    console.log("ws2 closed rejected");
  }

  // 4. util.markPromiseAsHandled
  const rejected = Promise.reject(new Error("suppressed"));
  util.markPromiseAsHandled(rejected);
  // Let a timer tick pass to ensure no unhandledRejection terminates the process
  await new Promise<void>((resolve) => setTimeout(resolve, 10));
  console.log("handled: ok");
}

await main();
