import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

const source = await readFile(new URL("../../runtime/browser/tsllvm.js", import.meta.url), "utf8");
const { Host } = await import("data:text/javascript;base64," + Buffer.from(
  source + "\nexport { Host };\n//# sourceURL=tsllvm-host-under-test.js",
).toString("base64"));

function host() {
  const h = new Host("test.wasm", { args: [], env: {} });
  h.forgotten = [];
  h.calls = new Map();
  let nextCall = 0;
  h.exports = {
    tsllvm_dom_forget: (id) => h.forgotten.push(id),
    tsllvm_dom_prepare: (id, value) => {
      const token = ++nextCall;
      h.calls.set(token, { id, value });
      return token;
    },
    tsllvm_dom_release: (token) => {
      assert.ok(h.calls.has(token), "an invocation is released once");
      h.release(h.calls.get(token).value);
      h.calls.delete(token);
    },
    tsllvm_turn: () => -1,
  };
  h.syncExports = h.exports;
  h.post = () => {};
  return h;
}

test("stream output batches a burst without losing bytes before exit", (t) => {
  t.mock.method(console, "log", () => {});
  const h = host();
  const posts = [];
  h.post = (path, bytes) => posts.push({ path, bytes });
  const bytes = new Uint8Array(128);
  const expected = [];
  for (let i = 0; i < 2000; i++) {
    bytes.fill(65 + i % 26);
    expected.push(bytes.slice());
    h.write(1, bytes);
  }
  h.finish(7);
  assert.equal(posts.at(-1).path, "/tsllvm/exit?code=7");
  const output = posts.slice(0, -1);
  assert.ok(output.length < 100, "output must not require a request per write");
  assert.deepEqual(Buffer.concat(output.map(p => p.bytes)), Buffer.concat(expected));
});

test("stream switches retain order and an open page flushes each turn", async (t) => {
  t.mock.method(console, "log", () => {});
  t.mock.method(console, "error", () => {});
  const h = host();
  const posts = [];
  h.post = (path, bytes) => posts.push([path, Array.from(bytes)]);
  h.write(1, new Uint8Array([65]));
  h.write(1, new Uint8Array([66]));
  h.write(2, new Uint8Array([67]));
  h.write(1, new Uint8Array([68]));
  await Promise.resolve();
  assert.deepEqual(posts, [
    ["/tsllvm/out?fd=1", [65, 66]],
    ["/tsllvm/out?fd=2", [67]],
    ["/tsllvm/out?fd=1", [68]],
  ]);
});

test("a once listener unregisters before invoking a synchronous callback", () => {
  const h = host();
  const target = new EventTarget();
  let calls = 0;
  h.depth = 1;
  h.syncExports = { tsllvm_dom_fire: () => {
    assert.equal(h.depth, 2);
    assert.equal(h.listeners.size, 0);
    calls++;
  } };
  h.listen(h.hold(target), "ping", 1, true);
  target.dispatchEvent(new Event("ping"));
  target.dispatchEvent(new Event("ping"));
  assert.equal(calls, 1);
  assert.equal(h.depth, 1);
  assert.equal(h.calls.size, 0);
});

test("synchronous exceptions return to dispatchEvent without a rejected promising wrapper", () => {
  const h = host();
  const error = new Error("callback threw");
  h.depth = 1;
  h.syncExports = { tsllvm_dom_fire: () => { throw error; } };
  h.listen(h.hold(new EventTarget()), "ping", 1, false);
  assert.throws(() => h.listeners.get(1).f(new Event("ping")), (e) => e === error);
  assert.equal(h.depth, 1);
  assert.equal(h.calls.size, 0);
  assert.equal(h.finished, false);
});

test("a listener keeps an idle page callable until removed", () => {
  const h = host();
  const target = new EventTarget();
  let calls = 0;
  h.exports.tsllvm_dom_fire = () => { calls++; };
  h.listen(h.hold(target), "ping", 1, false);
  h.schedule(-1);
  assert.equal(h.finished, false);
  target.dispatchEvent(new Event("ping"));
  assert.equal(calls, 1);
  assert.equal(h.finished, false);
  h.unlisten(0, "", 1);
  h.schedule(-1);
  assert.equal(h.exitCode, 0);
});

test("a suspended callback owns its invocation until rejection", async () => {
  const h = host();
  let reject;
  h.exports.tsllvm_dom_fire = () => new Promise((_resolve, fail) => { reject = fail; });
  const running = h.domCall("tsllvm_dom_fire", 1, h.hold({}));
  assert.equal(h.calls.size, 1);
  await Promise.resolve();
  assert.equal(h.calls.size, 1);
  reject(new Error("callback rejected"));
  await assert.rejects(running, /callback rejected/);
  assert.equal(h.calls.size, 0);
});

test("a rejected observer construction releases its callback", () => {
  const h = host();
  assert.throws(() => h.observer(() => { throw new Error("invalid options"); }, 8), /invalid options/);
  assert.deepEqual(h.forgotten, [8]);
});

test("a timed wait removes its wake registration", async () => {
  const h = host();
  h.jspi = true;
  h.pending = 1;
  assert.equal(await h.wait(0), 1);
  assert.equal(h.suspended, 0);
  assert.equal(h.waiters.length, 0);
});

test("a delivery wakes its snapshot, leaving new waits for a later delivery", async () => {
  const h = host();
  const seen = [];
  h.waiters.push(() => {
    seen.push("first");
    queueMicrotask(() => h.waiters.push(() => seen.push("new")));
  });
  h.waiters.push(() => seen.push("second"));
  h.wake();
  await new Promise(setImmediate);
  assert.deepEqual(seen, ["first", "second"]);
  assert.equal(h.waiters.length, 1);
  h.wake();
  assert.deepEqual(seen, ["first", "second", "new"]);
});

test("observations survive delivery and unobserving a different target", () => {
  const h = host();
  const obj = { disconnect() {} };
  const self = h.hold(h.observer(() => obj, 1));
  const a = h.hold({});
  const b = h.hold({});
  const imports = h.observing({
    ResizeObserver_observe() {},
    ResizeObserver_unobserve() {},
    ResizeObserver_disconnect() {},
  });
  h.giveValues = () => 0;
  h.exports.tsllvm_dom_notify = () => {};
  imports.ResizeObserver_observe(self, a);
  imports.ResizeObserver_observe(self, b);
  h.notify(1, [], obj);
  assert.equal(h.finished, false);
  imports.ResizeObserver_unobserve(self, a);
  assert.equal(h.armed.get(obj).size, 1);
  h.schedule(-1);
  assert.equal(h.finished, false);
  imports.ResizeObserver_disconnect(self);
  h.schedule(-1);
  assert.equal(h.exitCode, 0);
});

test("disposing an observer releases its callback once and stops future observations", () => {
  const h = host();
  let disconnected = 0;
  const obj = { disconnect: () => disconnected++ };
  const self = h.hold(h.observer(() => obj, 7));
  const alias = h.hold(obj);
  const imports = h.observing({ ResizeObserver_observe() {} });
  imports.ResizeObserver_observe(self, h.hold({}));
  h.disposeObserver(alias);
  h.disposeObserver(self);
  assert.equal(disconnected, 1);
  assert.deepEqual(h.forgotten, [7]);
  assert.equal(h.armed.size, 0);
  assert.throws(() => imports.ResizeObserver_observe(self, 0), /disposed/);
});

test("exit removes listeners and ignores subsequent events", () => {
  const h = host();
  const target = new EventTarget();
  h.exports.tsllvm_dom_fire = () => assert.fail("a listener fired after exit");
  h.listen(h.hold(target), "ping", 1, false);
  h.finish(0);
  target.dispatchEvent(new Event("ping"));
  assert.deepEqual(h.forgotten, [1]);
  assert.equal(h.listeners.size, 0);
});

test("closing a backpressured fetch releases the parked reader and pending work", async (t) => {
  const h = host();
  let delivered;
  const chunk = new Promise((resolve) => { delivered = resolve; });
  t.mock.method(globalThis, "fetch", async (_url, { signal }) => new Response(new ReadableStream({
    start(controller) {
      controller.enqueue(new Uint8Array([1]));
      signal.addEventListener("abort", () => controller.error(new Error("aborted")));
    },
  })));
  h.fetchGive = () => {};
  h.exports.tsllvm_fetch_head = () => {};
  h.exports.tsllvm_fetch_chunk = (id) => { h.fetchPull(id, false); delivered(); };
  h.fetchBegin(1, "https://example.com/stream", "GET", true);
  const sending = h.fetchSend(1);
  await chunk;
  assert.equal(h.pending, 1);
  h.tsllvm().fetch_close(1);
  let timer;
  try {
    await Promise.race([sending, new Promise((_resolve, reject) => {
      timer = setTimeout(() => reject(new Error("fetch stayed parked after close")), 100);
    })]);
  } finally {
    clearTimeout(timer);
  }
  assert.equal(h.pending, 0);
  assert.equal(h.fetches.size, 0);
});

test("input arriving during a promising turn does not lose the next turn", async () => {
  const h = host();
  let answer;
  let calls = 0;
  h.exports.tsllvm_turn = () => {
    calls++;
    return calls === 1 ? new Promise((resolve) => { answer = resolve; }) : -1;
  };
  const turning = h.turn();
  h.guard(() => {});
  answer(10);
  await turning;
  assert.equal(calls, 2);
  assert.equal(h.exitCode, 0);
});

test("deleting a GL buffer twice does not alias subsequent buffers", () => {
  const h = host();
  h.memory = new WebAssembly.Memory({ initial: 1 });
  let deletes = 0;
  h.gl = { createBuffer: () => ({}), deleteBuffer: () => { deletes++; } };
  const gl = h.glImports();
  const ids = new Uint32Array(h.memory.buffer, 0, 2);
  gl.glGenBuffers(1, 0);
  gl.glDeleteBuffers(1, 0);
  gl.glDeleteBuffers(1, 0);
  gl.glGenBuffers(2, 0);
  assert.equal(deletes, 1);
  assert.notEqual(ids[0], ids[1]);
  assert.notEqual(h.obj(ids[0]), h.obj(ids[1]));
});

test("relinking a program refreshes its uniform locations", () => {
  const h = host();
  let version = 0;
  h.cstr = () => "color";
  h.gl = {
    createProgram: () => ({}),
    linkProgram: () => { version++; },
    getUniformLocation: () => ({ version }),
    uniform1i: (location) => assert.equal(location.version, version),
  };
  const gl = h.glImports();
  const program = gl.glCreateProgram();
  gl.glLinkProgram(program);
  gl.glUniform1i(gl.glGetUniformLocation(program, 0), 1);
  gl.glLinkProgram(program);
  gl.glUniform1i(gl.glGetUniformLocation(program, 0), 2);
});

test("shader churn releases uniform locations and reuses their storage", () => {
  const h = host();
  h.cstr = () => "color";
  h.gl = {
    createProgram: () => ({}),
    deleteProgram: () => {},
    getUniformLocation: (program) => ({ program }),
    getParameter: () => null,
  };
  const gl = h.glImports();
  for (let i = 0; i < 10000; i++) {
    const program = gl.glCreateProgram();
    const uniform = gl.glGetUniformLocation(program, 0);
    assert.equal(gl.glGetUniformLocation(program, 0), uniform);
    gl.glDeleteProgram(program);
    gl.glDeleteProgram(program);
  }
  assert.equal(h.uniformsOf.size, 0);
  assert.equal(h.locations.filter(Boolean).length, 0);
  assert.ok(h.locations.length <= 2);
});

test("deleting the current program preserves uniforms until it is unbound", () => {
  const h = host();
  let current = null;
  h.cstr = () => "color";
  h.gl = {
    createProgram: () => ({}),
    useProgram: (program) => { current = program; },
    deleteProgram: () => {},
    getParameter: () => current,
    getUniformLocation: (program) => ({ program }),
    uniform1i: (location) => assert.equal(location.program, current),
  };
  const gl = h.glImports();
  const program = gl.glCreateProgram();
  gl.glUseProgram(program);
  const uniform = gl.glGetUniformLocation(program, 0);
  gl.glDeleteProgram(program);
  gl.glDeleteProgram(program);
  gl.glUniform1i(uniform, 1);
  assert.notEqual(h.obj(program), null);
  gl.glUseProgram(0);
  assert.equal(h.obj(program), null);
  assert.equal(h.locations[uniform], null);
});
