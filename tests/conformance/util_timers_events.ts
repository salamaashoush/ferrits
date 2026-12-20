import timers from "node:timers";
import * as tp from "node:timers/promises";
import util, {
  aborted,
  callbackify,
  debuglog,
  parseArgs,
  promisify,
  transferableAbortController,
  transferableAbortSignal,
} from "node:util";

async function main() {
  // 1. AbortSignal.prototype.onabort getter & null clearing
  const ac = new AbortController();
  console.log("onabort init:", ac.signal.onabort === null);
  let abortCount = 0;
  const handler = (_ev: Event): void => {
    abortCount++;
  };
  ac.signal.onabort = handler;
  console.log("onabort set:", ac.signal.onabort === handler);
  ac.signal.onabort = null;
  console.log("onabort cleared:", ac.signal.onabort === null);
  ac.signal.onabort = handler;
  ac.abort();
  console.log("onabort fired:", abortCount);

  // 2. timers.promises & node:timers/promises (setImmediate, scheduler.yield)
  const v1 = await timers.promises.setImmediate("imm-via-timers");
  const v2 = await tp.setImmediate("imm-via-tp");
  await timers.promises.scheduler.yield();
  const v4 = await timers.promises.setTimeout(1, "to-via-timers");
  console.log("timers.promises:", v1, v2, v4);

  // 3. util.aborted + transferableAbortController / Signal
  const ac2 = transferableAbortController();
  const sig2 = transferableAbortSignal(ac2.signal);
  console.log("transferable:", sig2 === ac2.signal);
  const pAborted = aborted(sig2, {});
  ac2.abort();
  await pAborted;
  await aborted(sig2, {});
  console.log("aborted ok");

  // 4. util.debuglog (disabled check; avoids pid mismatch vs Node)
  const d = debuglog("ferrits_unlikely_section_xyz");
  console.log("debuglog disabled:", d.enabled);
  d("ignored %s", "msg");

  // 5. util.promisify & util.callbackify
  function addCb(a: number, b: number, cb: (err: Error | null, res: number) => void): void {
    cb(null, a + b);
  }
  const addAsync = promisify<number>(addCb);
  console.log("promisify:", await addAsync(19, 23));

  async function mulAsync(a: number, b: number): Promise<number> {
    return a * b;
  }
  const mulCb = callbackify<number>(mulAsync);
  const mulResult = await new Promise<number>((resolve, reject) => {
    mulCb(6, 7, (err: Error | null, val: number) => {
      if (err) reject(err);
      else resolve(val);
    });
  });
  console.log("callbackify:", mulResult);

  // 6. util.parseArgs
  const parsed = parseArgs({
    args: ["-f", "--name=alice", "-a", "one", "-atwo", "--no-color", "--", "--pos1", "pos2"],
    options: {
      force: { type: "boolean", short: "f" },
      name: { type: "string", short: "n" },
      add: { type: "string", short: "a", multiple: true },
      color: { type: "boolean", default: true },
      fallback: { type: "string", default: "def" },
    },
    allowPositionals: true,
    allowNegative: true,
  });
  console.log(
    "parseArgs values:",
    parsed.values.force,
    parsed.values.name,
    JSON.stringify(parsed.values.add),
    parsed.values.color,
    parsed.values.fallback,
  );
  console.log("parseArgs positionals:", JSON.stringify(parsed.positionals));

  // Strict unknown option throws TypeError
  try {
    util.parseArgs({ args: ["--nope"], options: {} });
    console.log("FAIL unknown");
  } catch (e) {
    console.log("unknown threw:", e instanceof TypeError);
  }
}

main();
