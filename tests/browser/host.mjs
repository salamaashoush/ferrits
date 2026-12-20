import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";

const source = await readFile(new URL("../../runtime/browser/ferrits.js", import.meta.url), "utf8");
const { Host, ExitStatus } = await import("data:text/javascript;base64," + Buffer.from(
  source + "\nexport { Host, ExitStatus };\n//# sourceURL=ferrits-host-under-test.js",
).toString("base64"));
const rlSource = await readFile(new URL("../../packages/raylib/browser/raylib-host.js", import.meta.url), "utf8");
const { RaylibHost } = await import("data:text/javascript;base64," + Buffer.from(
  rlSource + "\nexport { RaylibHost };\n//# sourceURL=raylib-host-under-test.js",
).toString("base64"));

function host(options = {}) {
  const h = new Host("test.wasm", { args: [], env: {}, ...options });
  const rl = new RaylibHost(h);
  h.hostFinishers.push(() => rl.finish());
  h.rl = rl;
  h.glImports = () => rl.glImports();
  h.canvasInit = (...args) => rl.canvasInit(...args);
  h.canvasClose = () => rl.canvasClose();
  h.obj = (id) => rl.obj(id);
  Object.defineProperties(h, {
    gfxOwner: { get: () => rl.gfxOwner, set: (v) => { rl.gfxOwner = v; } },
    gl: { get: () => rl.gl, set: (v) => { rl.gl = v; } },
    uniformsOf: { get: () => rl.uniformsOf },
    locations: { get: () => rl.locations },
  });
  h.forgotten = [];
  h.calls = new Map();
  let nextCall = 0;
  h.exports = {
    ferrits_dom_forget: (id) => h.forgotten.push(id),
    ferrits_dom_prepare: (id, value) => {
      const token = ++nextCall;
      h.calls.set(token, { id, value });
      return token;
    },
    ferrits_dom_release: (token) => {
      assert.ok(h.calls.has(token), "an invocation is released once");
      h.release(h.calls.get(token).value);
      h.calls.delete(token);
    },
    ferrits_turn: () => -1,
  };
  h.syncExports = h.exports;
  h.post = () => {};
  return h;
}

class TrackedTarget extends EventTarget {
  registrations = [];
  removals = [];

  addEventListener(type, callback, options) {
    const capture = typeof options === "boolean" ? options : !!options?.capture;
    if (!this.registrations.some(r => r.type === type && r.callback === callback && r.capture === capture)) {
      this.registrations.push({ type, callback, capture });
    }
    super.addEventListener(type, callback, options);
  }

  removeEventListener(type, callback, options) {
    const capture = typeof options === "boolean" ? options : !!options?.capture;
    this.removals.push({ type, callback, capture });
    this.registrations = this.registrations.filter(r => r.type !== type || r.callback !== callback || r.capture !== capture);
    super.removeEventListener(type, callback, options);
  }
}

function page(t) {
  const document = new TrackedTarget();
  const window = new TrackedTarget();
  const nodes = new Set();
  const frames = new Map();
  let nextFrame = 0;
  const observers = [];
  const media = [];
  const navigator = {};
  window.devicePixelRatio = 1;
  window.matchMedia = query => {
    const target = new TrackedTarget();
    target.media = query;
    media.push(target);
    return target;
  };
  class Canvas extends TrackedTarget {
    style = {};
    width = 300;
    height = 150;
    id = "";
    isConnected = false;
    parentNode = null;
    removed = 0;
    requests = [];
    kind = null;
    context = null;
    rejectContext = false;
    hidden = false;
    value = "";
    attributes = new Map();
    captures = new Set();
    releasedCaptures = [];

    getContext(kind, options) {
      this.requests.push({ kind, options });
      if (this.rejectContext || (this.kind !== null && this.kind !== kind)) return null;
      this.kind = kind;
      this.context ??= { canvas: this, kind };
      return this.context;
    }

    getBoundingClientRect() { return this.rect ?? { left: 0, top: 0, width: this.width, height: this.height }; }
    getRootNode() { return document; }
    setAttribute(name, value) { this.attributes.set(name, String(value)); }
    getAttribute(name) { return this.attributes.get(name) ?? null; }
    focus() { document.activeElement = this; }
    blur() { if (document.activeElement === this) document.activeElement = null; }
    setPointerCapture(id) { this.captures.add(id); }
    hasPointerCapture(id) { return this.captures.has(id); }
    releasePointerCapture(id) { this.captures.delete(id); this.releasedCaptures.push(id); }
    get nextSibling() {
      const children = [...nodes];
      return children[children.indexOf(this) + 1] ?? null;
    }
    remove() {
      this.removed++;
      this.isConnected = false;
      this.parentNode = null;
      nodes.delete(this);
    }
  }
  document.body = {
    append(node) { nodes.add(node); node.isConnected = true; node.parentNode = this; },
    insertBefore(node, next) {
      const children = [...nodes];
      const index = next === null ? children.length : children.indexOf(next);
      assert.ok(index >= 0);
      children.splice(index, 0, node);
      nodes.clear();
      for (const child of children) nodes.add(child);
      node.isConnected = true;
      node.parentNode = this;
    },
  };
  document.createElement = name => {
    assert.ok(name === "canvas" || name === "textarea");
    const node = new Canvas();
    node.tagName = name.toUpperCase();
    return node;
  };
  document.getElementById = id => [...nodes].find(node => node.id === id) ?? null;
  class ResizeObserver {
    targets = new Set();
    disconnected = 0;
    constructor(callback) { this.callback = callback; observers.push(this); }
    observe(target) { this.targets.add(target); }
    disconnect() { this.targets.clear(); this.disconnected++; }
    deliver(target, width, height, pixels) {
      if (this.targets.has(target)) this.callback([{ target, contentRect: { width, height },
        devicePixelContentBoxSize: pixels ? [pixels] : undefined }]);
    }
  }
  const introduced = [];
  for (const [name, value] of Object.entries({ document, window, navigator, ResizeObserver, screen: { width: 1920, height: 1080 },
    getComputedStyle(node) { return { writingMode: node.style.writingMode ?? "horizontal-tb" }; },
    requestAnimationFrame(callback) { const id = ++nextFrame; frames.set(id, callback); return id; },
    cancelAnimationFrame(id) { frames.delete(id); },
  })) {
    if (!Object.hasOwn(globalThis, name)) {
      Object.defineProperty(globalThis, name, { value: typeof value === "function" ? value : undefined,
        configurable: true, writable: true });
      introduced.push(name);
    }
    if (Object.getOwnPropertyDescriptor(globalThis, name).get) t.mock.getter(globalThis, name, () => value);
    else if (typeof value === "function") t.mock.method(globalThis, name, value);
    else t.mock.property(globalThis, name, value);
  }
  t.after(() => {
    t.mock.restoreAll();
    for (const name of introduced) delete globalThis[name];
  });
  return { document, window, navigator, nodes, frames, observers, media, Canvas };
}

function packetHost() {
  const h = host();
  h.memory = new WebAssembly.Memory({ initial: 1 });
  h.room = 1024;
  h.exports.ferrits_dom_room = () => h.room;
  h.packet = length => {
    const view = new DataView(h.memory.buffer, h.room, length);
    const count = view.getInt32(0, true);
    const strings = [];
    let at = 4;
    for (let i = 0; i < count; i++) {
      const bytes = view.getInt32(at, true);
      at += 4;
      strings.push(new TextDecoder().decode(new Uint8Array(h.memory.buffer, h.room + at, bytes)));
      at += bytes;
    }
    assert.equal(at, length);
    return strings;
  };
  return h;
}

function windowHost() {
  const h = packetHost();
  h.ready = 0;
  h.exports.ferrits_window_ready = () => h.ready++;
  return h;
}

function readWindow(h, owner) {
  const length = h.windowRead(owner, 64, 224);
  if (length < 0) return null;
  const view = h.view();
  return { strings: h.packet(length),
    numbers: Array.from({ length: 17 }, (_, i) => view.getFloat64(64 + i * 8, true)),
    ids: [view.getBigInt64(224, true), view.getBigInt64(232, true)] };
}

function drainWindow(h, owner) {
  const events = [];
  for (;;) {
    const event = readWindow(h, owner);
    if (event === null) return events;
    events.push(event);
  }
}

function event(type, fields = {}) {
  return Object.assign(new Event(type, { cancelable: true }), fields);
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
  assert.equal(posts.at(-1).path, "/ferrits/exit?code=7");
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
    ["/ferrits/out?fd=1", [65, 66]],
    ["/ferrits/out?fd=2", [67]],
    ["/ferrits/out?fd=1", [68]],
  ]);
});

test("a once listener unregisters before invoking a synchronous callback", () => {
  const h = host();
  const target = new EventTarget();
  let calls = 0;
  h.depth = 1;
  h.syncExports = { ferrits_dom_fire: () => {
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
  h.syncExports = { ferrits_dom_fire: () => { throw error; } };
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
  h.exports.ferrits_dom_fire = () => { calls++; };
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
  h.exports.ferrits_dom_fire = () => new Promise((_resolve, fail) => { reject = fail; });
  const running = h.domCall("ferrits_dom_fire", 1, h.hold({}));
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
  h.exports.ferrits_dom_notify = () => {};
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
  h.exports.ferrits_dom_fire = () => assert.fail("a listener fired after exit");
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
  h.exports.ferrits_fetch_head = () => {};
  h.exports.ferrits_fetch_chunk = (id) => { h.fetchPull(id, false); delivered(); };
  h.fetchBegin(1, "https://example.com/stream", "GET", true);
  const sending = h.fetchSend(1);
  await chunk;
  assert.equal(h.pending, 1);
  h.ferrits().fetch_close(1);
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
  h.exports.ferrits_turn = () => {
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

test("plain canvas creation owns its node without choosing a renderer", (t) => {
  const p = page(t);
  const h = host();
  const owner = h.openCanvas(100, 80, 2);
  assert.equal(owner.created, true);
  assert.equal(owner.closed, false);
  assert.equal(owner.refed, true);
  assert.equal(owner.width, 100);
  assert.equal(owner.height, 80);
  assert.equal(owner.scale, 2);
  assert.equal(owner.canvas.width, 200);
  assert.equal(owner.canvas.height, 160);
  assert.deepEqual(owner.canvas.requests, []);
  assert.equal(owner.contextKind, null);
  assert.equal(p.nodes.size, 1);
  h.closeCanvas(owner);
  h.closeCanvas(owner);
  assert.equal(owner.closed, true);
  assert.equal(owner.canvas.removed, 1);
  assert.equal(h.canvases.size, 0);
  assert.equal(p.nodes.size, 0);
});

test("foreign canvases survive close and peer listeners retain their capture options", (t) => {
  const p = page(t);
  const foreign = new p.Canvas();
  foreign.id = "ferrits";
  p.document.body.append(foreign);
  const h = host();
  const first = h.openCanvas(100, 80, 1);
  const second = h.openCanvas(60, 40, 1);
  assert.equal(first.canvas, foreign);
  assert.equal(first.created, false);
  assert.notEqual(second.canvas, foreign);
  assert.equal(second.created, true);
  const calls = [];
  h.listenOwned(first, p.document, "ping", () => calls.push("first"), { capture: true, passive: true });
  h.listenOwned(second, p.document, "ping", () => calls.push("second"), { capture: false });
  p.document.dispatchEvent(new Event("ping"));
  assert.deepEqual(calls, ["first", "second"]);
  h.closeCanvas(first);
  assert.equal(foreign.isConnected, true);
  assert.equal(foreign.removed, 0);
  assert.equal(h.listeners.size, 1);
  assert.equal(p.document.registrations.length, 1);
  assert.equal(p.document.removals[0].capture, true);
  p.document.dispatchEvent(new Event("ping"));
  assert.deepEqual(calls, ["first", "second", "second"]);
  h.closeCanvas(second);
  assert.equal(second.canvas.removed, 1);
  assert.equal(p.document.registrations.length, 0);
  assert.equal(p.document.removals[1].capture, false);
  p.document.dispatchEvent(new Event("ping"));
  assert.deepEqual(calls, ["first", "second", "second"]);
  assert.equal(foreign.isConnected, true);
});

test("an explicit canvas has one owner across hosts and can be reclaimed after close", (t) => {
  const p = page(t);
  const foreign = new p.Canvas();
  p.document.body.append(foreign);
  const a = host({ canvas: foreign });
  const b = host({ canvas: foreign });
  const owner = a.openCanvas(100, 80, 1);
  assert.throws(() => a.openCanvas(1, 1, 1, foreign), /owner/);
  assert.throws(() => b.openCanvas(1, 1, 1), /another host/);
  assert.throws(() => b.openCanvas(1, 1, 1, foreign), /owner/);
  assert.throws(() => b.closeCanvas(owner), /another host/);
  assert.equal(a.canvases.size, 1);
  assert.equal(b.canvases.size, 0);
  a.closeCanvas(owner);
  const next = b.openCanvas(30, 20, 1, foreign);
  assert.equal(next.canvas, foreign);
  assert.throws(() => a.canvasContext(next, "webgl2", {}), /foreign/);
  b.closeCanvas(next);
  assert.equal(foreign.removed, 0);
});

test("a canvas context stays exclusive and same-kind requests reuse it", (t) => {
  page(t);
  const h = host();
  const owner = h.openCanvas(100, 80, 1);
  const gl = h.canvasContext(owner, "webgl2", { alpha: false });
  assert.ok(gl);
  assert.equal(h.canvasContext(owner, "webgl2", { alpha: true }), gl);
  assert.equal(h.canvasContext(owner, "webgpu", {}), null);
  assert.equal(h.canvasContext(owner, "2d", {}), null);
  assert.equal(owner.canvas.requests.length, 1);
  h.closeCanvas(owner);
  assert.throws(() => h.canvasContext(owner, "webgl2", {}), /closed/);
  const next = h.openCanvas(100, 80, 1);
  assert.notEqual(next.canvas, owner.canvas);
  assert.ok(h.canvasContext(next, "webgpu", {}));
  h.closeCanvas(next);
});

test("unref canvas listeners deliver while other work lives but cannot keep the host alive", (t) => {
  page(t);
  const h = host();
  const owner = h.openCanvas(100, 80, 1);
  let calls = 0;
  h.listenOwned(owner, owner.canvas, "ping", () => calls++, { capture: true });
  h.schedule(-1);
  assert.equal(h.finished, false);
  owner.refed = false;
  h.pending = 1;
  h.schedule(-1);
  assert.equal(h.finished, false);
  owner.canvas.dispatchEvent(new Event("ping"));
  assert.equal(calls, 1);
  owner.refed = true;
  h.pending = 0;
  h.schedule(-1);
  assert.equal(h.finished, false);
  owner.refed = false;
  h.schedule(-1);
  assert.equal(h.exitCode, 0);
  assert.equal(owner.closed, true);
  assert.equal(owner.canvas.registrations.length, 0);
  assert.deepEqual(h.forgotten, []);
  owner.canvas.dispatchEvent(new Event("ping"));
  assert.equal(calls, 1);
});

test("finish closes every canvas but forgets only ordinary DOM listener IDs", (t) => {
  const p = page(t);
  const foreign = new p.Canvas();
  p.document.body.append(foreign);
  const h = host({ canvas: foreign });
  const a = h.openCanvas(100, 80, 1);
  const b = h.openCanvas(50, 40, 1);
  h.listenOwned(a, foreign, "ping", () => assert.fail("closed canvas delivered"));
  h.listenOwned(b, p.window, "ping", () => assert.fail("closed peer delivered"));
  h.listen(h.hold(p.document), "app", 42, false);
  h.finish(7);
  h.finish(8);
  assert.equal(h.exitCode, 7);
  assert.deepEqual(h.forgotten, [42]);
  assert.equal(h.canvases.size, 0);
  assert.equal(h.listeners.size, 0);
  assert.equal(foreign.registrations.length, 0);
  assert.equal(p.window.registrations.length, 0);
  assert.equal(p.document.registrations.length, 0);
  assert.equal(foreign.removed, 0);
  assert.equal(b.canvas.removed, 1);
  foreign.dispatchEvent(new Event("ping"));
  p.window.dispatchEvent(new Event("ping"));
  assert.throws(() => h.openCanvas(1, 1, 1), /finished/);
});

test("failed WebGL creation releases ownership and reopening does not duplicate input listeners", (t) => {
  const p = page(t);
  const foreign = new p.Canvas();
  p.document.body.append(foreign);
  foreign.rejectContext = true;
  const h = host({ canvas: foreign });
  let keys = 0;
  h.exports.ferrits_key = () => keys++;
  h.exports.ferrits_char = () => {};
  assert.equal(h.canvasInit(100, 80, 1), false);
  assert.equal(h.gfxOwner, null);
  assert.equal(h.canvases.size, 0);
  assert.equal(h.listeners.size, 0);
  assert.equal(foreign.removed, 0);
  foreign.rejectContext = false;
  assert.equal(h.canvasInit(100, 80, 1), true);
  const listeners = h.listeners.size;
  assert.ok(listeners > 0);
  assert.equal(h.canvasInit(100, 80, 1), false);
  assert.equal(h.listeners.size, listeners);
  h.canvasClose();
  assert.equal(h.listeners.size, 0);
  assert.equal(foreign.registrations.length, 0);
  assert.equal(p.document.registrations.length, 0);
  assert.equal(p.window.registrations.length, 0);
  assert.equal(h.canvasInit(100, 80, 1), true);
  assert.equal(h.listeners.size, listeners);
  foreign.dispatchEvent(Object.assign(new Event("keydown"), { code: "KeyA", key: "a", repeat: false }));
  assert.equal(keys, 1);
  assert.equal(h.finished, false);
  h.canvasClose();
  assert.equal(foreign.removed, 0);
});

test("an old file drop cannot deliver into a reopened graphics owner", async (t) => {
  page(t);
  for (const reject of [false, true]) {
    const h = host();
    let settle;
    const data = new Promise((resolve, fail) => { settle = reject ? fail : resolve; });
    const writes = [];
    const deliveries = [];
    h.putFile = (...args) => writes.push(args);
    h.exports.ferrits_drop_room = () => { deliveries.push("room"); return 16; };
    h.exports.ferrits_drop = () => deliveries.push("drop");
    assert.equal(h.canvasInit(100, 80, 1), true);
    const previous = h.gfxOwner;
    previous.canvas.dispatchEvent(Object.assign(new Event("drop", { cancelable: true }), {
      dataTransfer: { files: [{ name: "salama.txt", arrayBuffer: () => data }] },
    }));
    assert.equal(h.pending, 0);
    h.canvasClose();
    assert.equal(h.canvasInit(100, 80, 1), true);
    const current = h.gfxOwner;
    settle(reject ? new Error("old file read failed") : new Uint8Array([1, 2]).buffer);
    await new Promise(setImmediate);
    assert.equal(h.pending, 0);
    assert.equal(h.finished, false);
    assert.equal(h.gfxOwner, current);
    assert.deepEqual(writes, []);
    assert.deepEqual(deliveries, []);
    assert.equal(previous.canvas.registrations.length, 0);
    h.canvasClose();
  }
});

test("a failed live file drop reports failure and tears down its canvas", async (t) => {
  page(t);
  t.mock.method(console, "error", () => {});
  const h = host();
  assert.equal(h.canvasInit(100, 80, 1), true);
  const owner = h.gfxOwner;
  owner.canvas.dispatchEvent(Object.assign(new Event("drop", { cancelable: true }), {
    dataTransfer: { files: [{ name: "salama.txt", arrayBuffer: async () => { throw new Error("read failed"); } }] },
  }));
  assert.equal(h.pending, 0);
  await new Promise(setImmediate);
  assert.equal(h.pending, 0);
  assert.equal(h.exitCode, 1);
  assert.equal(owner.closed, true);
  assert.equal(h.canvases.size, 0);
  assert.equal(h.listeners.size, 0);
  assert.equal(owner.canvas.registrations.length, 0);
  assert.deepEqual(h.forgotten, []);
});

test("closing or unrefing the last canvas exits before an unresolved file read completes", async (t) => {
  page(t);
  for (const unref of [false, true]) {
    const h = host();
    let resolve;
    const data = new Promise(answer => { resolve = answer; });
    const writes = [];
    let deliveries = 0;
    h.putFile = (...args) => writes.push(args);
    h.exports.ferrits_drop_room = () => { deliveries++; return 16; };
    h.exports.ferrits_drop = () => { deliveries++; };
    assert.equal(h.canvasInit(100, 80, 1), true);
    const owner = h.gfxOwner;
    owner.canvas.dispatchEvent(Object.assign(new Event("drop", { cancelable: true }), {
      dataTransfer: { files: [{ name: "salama.txt", arrayBuffer: () => data }] },
    }));
    assert.equal(h.pending, 0);
    h.schedule(-1);
    assert.equal(h.finished, false);
    if (unref) owner.refed = false;
    else h.canvasClose();
    h.schedule(-1);
    assert.equal(h.exitCode, 0);
    assert.equal(owner.closed, true);
    assert.equal(h.canvases.size, 0);
    assert.equal(h.listeners.size, 0);
    resolve(new Uint8Array([1, 2]).buffer);
    await new Promise(setImmediate);
    assert.equal(h.pending, 0);
    assert.equal(h.exitCode, 0);
    assert.deepEqual(writes, []);
    assert.equal(deliveries, 0);
  }
});

test("a throwing context request releases ownership before a successful retry", (t) => {
  const p = page(t);
  const foreign = new p.Canvas();
  p.document.body.append(foreign);
  const h = host({ canvas: foreign });
  const failure = new Error("context creation failed");
  t.mock.method(foreign, "getContext", () => { throw failure; }, { times: 1 });
  assert.throws(() => h.canvasInit(100, 80, 1), error => error === failure);
  assert.equal(h.gfxOwner, null);
  assert.equal(h.gl, null);
  assert.equal(h.canvases.size, 0);
  assert.equal(h.listeners.size, 0);
  assert.equal(foreign.removed, 0);
  assert.equal(foreign.isConnected, true);
  assert.equal(h.canvasInit(100, 80, 1), true);
  assert.equal(h.gfxOwner.canvas, foreign);
  h.canvasClose();
});

test("focus may close the graphics owner during initialization without leaving listeners", (t) => {
  const p = page(t);
  const foreign = new p.Canvas();
  p.document.body.append(foreign);
  const h = host({ canvas: foreign });
  let closed;
  t.mock.method(foreign, "focus", () => {
    closed = h.gfxOwner;
    h.canvasClose();
  }, { times: 1 });
  assert.equal(h.canvasInit(100, 80, 1), false);
  assert.equal(closed.closed, true);
  assert.equal(h.gfxOwner, null);
  assert.equal(h.gl, null);
  assert.equal(h.canvases.size, 0);
  assert.equal(h.listeners.size, 0);
  assert.equal(foreign.registrations.length, 0);
  assert.equal(p.document.registrations.length, 0);
  assert.equal(p.window.registrations.length, 0);
  assert.equal(foreign.removed, 0);
  assert.equal(h.canvasInit(100, 80, 1), true);
  h.canvasClose();
});

const canvasModes = [
  ["fullscreen", "fullscreenElement", "requestFullscreen", "exitFullscreen"],
  ["pointerLock", "pointerLockElement", "requestPointerLock", "exitPointerLock"],
];

test("late promised mode grants after close or finish exit before releasing the canvas claim", async (t) => {
  const p = page(t);
  for (const [mode, property, request, exit] of canvasModes) {
    for (const finish of [false, true]) {
      const canvas = new p.Canvas();
      p.document.body.append(canvas);
      p.document[property] = null;
      const h = host({ canvas });
      const next = host({ canvas });
      const owner = h.openCanvas(100, 80, 1);
      let grant;
      canvas[request] = () => new Promise(resolve => {
        grant = () => { p.document[property] = canvas; resolve(); };
      });
      let exits = 0;
      p.document[exit] = async () => {
        assert.equal(p.document[property], canvas);
        exits++;
        p.document[property] = null;
      };
      const transition = h.canvasMode(owner, mode, true);
      assert.equal(owner.leases, 1);
      assert.equal(h.listeners.size, 0);
      assert.equal(p.document.registrations.length, 0);
      if (finish) h.finish(0);
      else { h.closeCanvas(owner); h.schedule(-1); }
      assert.equal(h.exitCode, 0);
      assert.equal(owner.closed, true);
      assert.equal(h.pending, 0);
      assert.equal(h.listeners.size, 0);
      assert.deepEqual(h.forgotten, []);
      assert.throws(() => next.openCanvas(100, 80, 1, canvas), /owner/);
      grant();
      await transition;
      assert.equal(exits, 1);
      assert.equal(p.document[property], null);
      assert.equal(owner.leases, 0);
      assert.equal(h.listeners.size, 0);
      assert.equal(p.document.registrations.length, 0);
      assert.deepEqual(h.forgotten, []);
      const replacement = next.openCanvas(100, 80, 1, canvas);
      next.closeCanvas(replacement);
      assert.equal(canvas.removed, 0);
    }
  }
});

test("void pointer-lock APIs settle through change and error events and remove transition listeners", async (t) => {
  const p = page(t);
  for (const fail of [false, true]) {
    const h = host();
    const owner = h.openCanvas(100, 80, 1);
    p.document.pointerLockElement = null;
    owner.canvas.requestPointerLock = () => {};
    const pending = h.canvasMode(owner, "pointerLock", true);
    assert.equal(h.listeners.size, 2);
    if (fail) {
      p.document.dispatchEvent(new Event("pointerlockerror"));
      await assert.rejects(pending, /requestPointerLock failed/);
    } else {
      p.document.pointerLockElement = owner.canvas;
      p.document.dispatchEvent(new Event("pointerlockchange"));
      await pending;
      assert.equal(p.document.pointerLockElement, owner.canvas);
      p.document.exitPointerLock = () => {};
      const leaving = h.canvasMode(owner, "pointerLock", false);
      h.closeCanvas(owner);
      assert.equal(owner.leases, 1);
      assert.equal(h.listeners.size, 2);
      p.document.pointerLockElement = null;
      p.document.dispatchEvent(new Event("pointerlockchange"));
      await leaving;
    }
    assert.equal(owner.leases, 0);
    assert.equal(h.listeners.size, 0);
    assert.equal(p.document.registrations.length, 0);
    assert.deepEqual(h.forgotten, []);
    h.closeCanvas(owner);
  }
});

test("closing one canvas exits only modes belonging to that canvas", async (t) => {
  const p = page(t);
  const h = host();
  const a = h.openCanvas(100, 80, 1);
  const b = h.openCanvas(60, 40, 1);
  p.document.fullscreenElement = b.canvas;
  p.document.pointerLockElement = b.canvas;
  const exits = [];
  for (const [mode, property, , exit] of canvasModes) {
    p.document[exit] = async () => {
      assert.equal(p.document[property], b.canvas);
      exits.push(mode);
      p.document[property] = null;
    };
  }
  h.closeCanvas(a);
  assert.deepEqual(exits, []);
  assert.equal(p.document.fullscreenElement, b.canvas);
  assert.equal(p.document.pointerLockElement, b.canvas);
  h.closeCanvas(b);
  await Promise.all(b.transitions.values());
  assert.deepEqual(exits.sort(), ["fullscreen", "pointerLock"]);
  assert.equal(p.document.fullscreenElement, null);
  assert.equal(p.document.pointerLockElement, null);
  assert.equal(b.leases, 0);
  assert.equal(h.listeners.size, 0);
  assert.deepEqual(h.forgotten, []);
});

test("turning a mode off during its request exits a late grant without closing the owner", async (t) => {
  const p = page(t);
  for (const [mode, property, request, exit] of canvasModes) {
    const h = host();
    const owner = h.openCanvas(100, 80, 1);
    p.document[property] = null;
    let grant;
    owner.canvas[request] = () => new Promise(resolve => {
      grant = () => { p.document[property] = owner.canvas; resolve(); };
    });
    let exits = 0;
    p.document[exit] = async () => { exits++; p.document[property] = null; };
    const entering = h.canvasMode(owner, mode, true);
    const leaving = h.canvasMode(owner, mode, false);
    assert.equal(entering, leaving);
    assert.equal(exits, 0);
    grant();
    await leaving;
    assert.equal(exits, 1);
    assert.equal(p.document[property], null);
    assert.equal(owner.closed, false);
    assert.equal(owner.leases, 0);
    assert.equal(h.listeners.size, 0);
    assert.equal(h.finished, false);
    h.closeCanvas(owner);
  }
});

test("rejected and throwing mode requests release leases and listeners", async (t) => {
  const p = page(t);
  for (const [mode, property, request] of canvasModes) {
    for (const synchronous of [false, true]) {
      const h = host();
      const owner = h.openCanvas(100, 80, 1);
      p.document[property] = null;
      const failure = new Error("mode denied");
      owner.canvas[request] = () => {
        if (synchronous) throw failure;
        return Promise.reject(failure);
      };
      await assert.rejects(h.canvasMode(owner, mode, true), error => error === failure);
      assert.equal(owner.leases, 0);
      assert.equal(owner.transitions.size, 0);
      assert.equal(h.listeners.size, 0);
      assert.equal(p.document.registrations.length, 0);
      assert.deepEqual(h.forgotten, []);
      assert.equal(h.finished, false);
      h.closeCanvas(owner);
      const next = host();
      next.closeCanvas(next.openCanvas(100, 80, 1, owner.canvas));
    }
  }
});

test("a mousedown focus callback may reopen graphics without delivering stale input", (t) => {
  page(t);
  const h = host();
  const motion = [], buttons = [];
  h.exports.ferrits_mouse_move = (...args) => motion.push(args);
  h.exports.ferrits_mouse_button = (...args) => buttons.push(args);
  assert.equal(h.canvasInit(100, 80, 1), true);
  const old = h.gfxOwner;
  t.mock.method(old.canvas, "focus", () => {
    h.canvasClose();
    assert.equal(h.canvasInit(140, 90, 1), true);
  });
  const click = () => Object.assign(new Event("mousedown", { cancelable: true }), {
    clientX: 14, clientY: 9, movementX: 2, movementY: 3, button: 0,
  });
  old.canvas.dispatchEvent(click());
  assert.equal(old.closed, true);
  assert.notEqual(h.gfxOwner, old);
  assert.equal(old.canvas.registrations.length, 0);
  assert.deepEqual(motion, []);
  assert.deepEqual(buttons, []);
  h.gfxOwner.canvas.dispatchEvent(click());
  assert.deepEqual(motion, [[14, 9, 2, 3]]);
  assert.deepEqual(buttons, [[0, 1]]);
  assert.equal(h.finished, false);
  h.canvasClose();
});

test("void pointer-lock transitions retain cleanup listeners through finish", async (t) => {
  const p = page(t);
  t.mock.method(console, "error", () => {});
  for (const fail of [false, true]) {
    const h = host();
    const owner = h.openCanvas(100, 80, 1);
    p.document.pointerLockElement = null;
    owner.canvas.requestPointerLock = () => {};
    let exits = 0;
    p.document.exitPointerLock = () => {
      exits++;
      p.document.pointerLockElement = null;
      p.document.dispatchEvent(new Event("pointerlockchange"));
    };
    const pending = h.canvasMode(owner, "pointerLock", true);
    h.finish(0);
    assert.equal(h.exitCode, 0);
    assert.equal(h.pending, 0);
    assert.equal(owner.closed, true);
    assert.equal(owner.leases, 1);
    assert.equal(h.listeners.size, 2);
    assert.ok([...h.listeners.values()].every(listener => listener.transition));
    assert.deepEqual(h.forgotten, []);
    const next = host();
    assert.throws(() => next.openCanvas(100, 80, 1, owner.canvas), /owner/);
    if (fail) {
      p.document.dispatchEvent(new Event("pointerlockerror"));
      await assert.rejects(pending, /requestPointerLock failed/);
    } else {
      p.document.pointerLockElement = owner.canvas;
      p.document.dispatchEvent(new Event("pointerlockchange"));
      await pending;
    }
    assert.equal(exits, fail ? 0 : 1);
    assert.equal(h.exitCode, 0);
    assert.equal(owner.leases, 0);
    assert.equal(h.listeners.size, 0);
    assert.equal(p.document.registrations.length, 0);
    assert.deepEqual(h.forgotten, []);
    next.closeCanvas(next.openCanvas(100, 80, 1, owner.canvas));
  }
});

test("a pending mode exit reconciles a later request to enter again", async (t) => {
  const p = page(t);
  for (const [mode, property, request, exit] of canvasModes) {
    const h = host();
    const owner = h.openCanvas(100, 80, 1);
    p.document[property] = owner.canvas;
    let finishExit;
    let entries = 0;
    p.document[exit] = () => new Promise(resolve => {
      finishExit = () => { p.document[property] = null; resolve(); };
    });
    owner.canvas[request] = async () => { entries++; p.document[property] = owner.canvas; };
    const leaving = h.canvasMode(owner, mode, false);
    assert.equal(h.canvasMode(owner, mode, true), leaving);
    assert.equal(owner.leases, 1);
    finishExit();
    await leaving;
    assert.equal(entries, 1);
    assert.equal(p.document[property], owner.canvas);
    assert.equal(owner.leases, 0);
    assert.equal(owner.transitions.size, 0);
    assert.equal(h.listeners.size, 0);
    assert.equal(owner.closed, false);
    p.document[exit] = async () => { p.document[property] = null; };
    await h.canvasMode(owner, mode, false);
    h.closeCanvas(owner);
  }
});

test("a queued peer cannot replace a newly granted mode and releases its failed claim", async (t) => {
  const p = page(t);
  for (const [mode, property, request, exit] of canvasModes) {
    const h = host();
    const a = h.openCanvas(100, 80, 1);
    const b = h.openCanvas(60, 40, 1);
    p.document[property] = null;
    let grant;
    a.canvas[request] = () => new Promise(resolve => {
      grant = () => { p.document[property] = a.canvas; resolve(); };
    });
    let peerRequests = 0;
    b.canvas[request] = async () => { peerRequests++; p.document[property] = b.canvas; };
    p.document[exit] = async () => { p.document[property] = null; };
    const first = h.canvasMode(a, mode, true);
    const queued = h.canvasMode(b, mode, true);
    assert.equal(a.leases, 1);
    assert.equal(b.leases, 1);
    assert.equal(peerRequests, 0);
    const rejected = assert.rejects(queued, /another element owns/);
    grant();
    await first;
    await rejected;
    assert.equal(peerRequests, 0);
    assert.equal(p.document[property], a.canvas);
    assert.equal(b.leases, 0);
    assert.equal(b.transitions.size, 0);
    assert.equal(h.listeners.size, 0);
    h.closeCanvas(b);
    const next = host();
    next.closeCanvas(next.openCanvas(60, 40, 1, b.canvas));
    await h.canvasMode(a, mode, false);
    h.closeCanvas(a);
  }
});

test("closing a queued peer releases its lease when the preceding request rejects", async (t) => {
  const p = page(t);
  for (const [mode, property, request] of canvasModes) {
    const h = host();
    const peer = host();
    const a = h.openCanvas(100, 80, 1);
    const b = peer.openCanvas(60, 40, 1);
    p.document[property] = null;
    let reject;
    const failure = new Error("first request denied");
    a.canvas[request] = () => new Promise((_resolve, fail) => { reject = fail; });
    let peerRequests = 0;
    b.canvas[request] = async () => { peerRequests++; };
    const first = h.canvasMode(a, mode, true);
    const queued = peer.canvasMode(b, mode, true);
    peer.closeCanvas(b);
    peer.schedule(-1);
    assert.equal(peer.exitCode, 0);
    assert.equal(b.leases, 1);
    const next = host();
    assert.throws(() => next.openCanvas(60, 40, 1, b.canvas), /owner/);
    const denied = assert.rejects(first, error => error === failure);
    reject(failure);
    await denied;
    await queued;
    assert.equal(peerRequests, 0);
    assert.equal(b.leases, 0);
    assert.equal(b.transitions.size, 0);
    assert.equal(peer.listeners.size, 0);
    assert.deepEqual(peer.forgotten, []);
    next.closeCanvas(next.openCanvas(60, 40, 1, b.canvas));
    h.closeCanvas(a);
  }
});

test("shadow-root mode ownership survives document retargeting until exit settles", async (t) => {
  const p = page(t);
  for (const [mode, property, request, exit] of canvasModes) {
    const canvas = new p.Canvas();
    p.document.body.append(canvas);
    const root = { [property]: canvas };
    canvas.getRootNode = () => root;
    p.document[property] = new TrackedTarget();
    const h = host({ canvas });
    const owner = h.openCanvas(100, 80, 1);
    let requests = 0;
    canvas[request] = () => { requests++; throw new Error("already-owned mode was requested again"); };
    await h.canvasMode(owner, mode, true);
    assert.equal(requests, 0);
    assert.equal(owner.leases, 0);
    let exits = 0;
    let finishExit;
    p.document[exit] = () => {
      exits++;
      return new Promise(resolve => {
        finishExit = () => { root[property] = null; p.document[property] = null; resolve(); };
      });
    };
    h.closeCanvas(owner);
    assert.equal(exits, 1);
    assert.equal(owner.closed, true);
    assert.equal(owner.leases, 1);
    const pending = owner.transitions.get(mode);
    assert.ok(pending);
    const next = host();
    assert.throws(() => next.openCanvas(100, 80, 1, canvas), /owner/);
    finishExit();
    await pending;
    assert.equal(root[property], null);
    assert.equal(owner.leases, 0);
    assert.equal(h.listeners.size, 0);
    assert.deepEqual(h.forgotten, []);
    next.closeCanvas(next.openCanvas(100, 80, 1, canvas));
    assert.equal(canvas.removed, 0);
  }
});

test("a queued mode reversal cannot replace an element activated during the pending exit", async (t) => {
  const p = page(t);
  for (const [mode, property, request, exit] of canvasModes) {
    const h = host();
    const owner = h.openCanvas(100, 80, 1);
    p.document[property] = owner.canvas;
    let finishExit;
    let exits = 0;
    p.document[exit] = () => {
      exits++;
      return new Promise(resolve => { finishExit = resolve; });
    };
    let requests = 0;
    owner.canvas[request] = async () => { requests++; p.document[property] = owner.canvas; };
    const pending = h.canvasMode(owner, mode, false);
    assert.equal(h.canvasMode(owner, mode, true), pending);
    assert.equal(owner.leases, 1);
    const foreign = new p.Canvas();
    p.document.body.append(foreign);
    p.document[property] = foreign;
    const rejected = assert.rejects(pending, { message: `ferrits: another element owns ${property}` });
    finishExit();
    await rejected;
    assert.equal(requests, 0);
    assert.equal(exits, 1);
    assert.equal(p.document[property], foreign);
    assert.equal(owner.leases, 0);
    assert.equal(owner.transitions.size, 0);
    assert.equal(h.listeners.size, 0);
    assert.deepEqual(h.forgotten, []);
    h.closeCanvas(owner);
    assert.equal(exits, 1);
    assert.equal(p.document[property], foreign);
    assert.equal(foreign.isConnected, true);
    assert.equal(foreign.removed, 0);
    p.document[property] = null;
  }
});

test("checked imports preserve raw results and strip only the error-out argument", () => {
  const h = packetHost();
  const object = {};
  const calls = [];
  const failure = new Error("unchecked failure");
  const raw = () => { throw failure; };
  const checked = h.checked({
    object(...args) { calls.push(args); return object; },
    wide() { return 0xffffffffffffffffn; },
    nothing() {},
    raw,
  }, ["raw"]);
  assert.equal(checked.object(9, "salama", 16), object);
  assert.deepEqual(calls, [[9, "salama"]]);
  assert.equal(checked.wide(16), 0xffffffffffffffffn);
  assert.equal(checked.nothing(16), undefined);
  assert.equal(h.view().getInt32(16, true), 0);
  assert.equal(checked.raw, raw);
  assert.throws(() => checked.raw(), error => error === failure);
});

test("checked imports preserve long binary-safe error fields after memory grows", () => {
  const h = packetHost();
  const old = h.view();
  const failure = { name: "Type\0Name\n\u{10348}", message: "salama\0line\n" + "\u00e9\u{10348}".repeat(700) };
  h.exports.ferrits_dom_room = size => {
    assert.ok(size > 512);
    h.memory.grow(1);
    h.room = 65536;
    return h.room;
  };
  const checked = h.checked({ fail() { throw failure; } });
  assert.equal(checked.fail(20), 0);
  assert.equal(old.buffer.byteLength, 0);
  const length = h.view().getInt32(20, true);
  assert.equal(length, 21 + new TextEncoder().encode(failure.name).length + new TextEncoder().encode(failure.message).length);
  assert.deepEqual(h.packet(length), ["Error", failure.name, failure.message]);
});

test("nested checked imports isolate their caller-owned error slots", () => {
  const h = packetHost();
  let nested;
  const checked = h.checked({
    inner() { throw { name: "Inner\0", message: "inner\nmessage" }; },
    outer(fail) {
      const result = checked.inner(24);
      const length = h.view().getInt32(24, true);
      nested = { result, length, strings: h.packet(length) };
      if (fail) throw { name: "Outer", message: "outer message".repeat(70) };
      return 73;
    },
  });
  assert.equal(checked.outer(false, 20), 73);
  assert.equal(h.view().getInt32(20, true), 0);
  assert.equal(nested.result, 0);
  assert.deepEqual(nested.strings, ["Error", "Inner\0", "inner\nmessage"]);
  assert.equal(checked.outer(true, 20), 0);
  assert.equal(h.view().getInt32(24, true), nested.length);
  assert.deepEqual(nested.strings, ["Error", "Inner\0", "inner\nmessage"]);
  assert.deepEqual(h.packet(h.view().getInt32(20, true)), ["Error", "Outer", "outer message".repeat(70)]);
});

test("checked imports pass Wasm exceptions and process exit through unchanged", () => {
  const h = packetHost();
  const wasm = new WebAssembly.Exception(new WebAssembly.Tag({ parameters: [] }), []);
  const exit = new ExitStatus(7);
  let packets = 0;
  h.giveError = () => { packets++; return 0; };
  const checked = h.checked({ wasm() { throw wasm; }, exit() { throw exit; } });
  assert.throws(() => checked.wasm(16), error => error === wasm);
  assert.throws(() => checked.exit(20), error => error === exit);
  assert.equal(packets, 0);
  assert.equal(h.view().getInt32(16, true), 0);
  assert.equal(h.view().getInt32(20, true), 0);
});

test("failed checked listener operations retain retryable bookkeeping", (t) => {
  const p = page(t);
  const h = packetHost();
  const target = h.hold(p.window);
  const addFailure = new Error("listener registration denied");
  const removeFailure = new Error("listener removal denied");
  const checked = h.checked({
    add(id) { h.listen(target, "ping", id, false); },
    remove(id) { h.unlisten(0, "", id); },
  });
  t.mock.method(p.window, "addEventListener", () => { throw addFailure; }, { times: 1 });
  assert.equal(checked.add(7, 16), 0);
  assert.deepEqual(h.packet(h.view().getInt32(16, true)), ["Error", "Error", addFailure.message]);
  assert.equal(h.listeners.size, 0);
  assert.equal(p.window.registrations.length, 0);
  h.view().setInt32(16, 0, true);
  checked.add(7, 16);
  assert.equal(h.view().getInt32(16, true), 0);
  assert.equal(h.listeners.size, 1);
  t.mock.method(p.window, "removeEventListener", () => { throw removeFailure; }, { times: 1 });
  assert.equal(checked.remove(7, 16), 0);
  assert.deepEqual(h.packet(h.view().getInt32(16, true)), ["Error", "Error", removeFailure.message]);
  assert.equal(h.listeners.size, 1);
  assert.equal(p.window.registrations.length, 1);
  let calls = 0;
  h.depth = 1;
  h.syncExports.ferrits_dom_fire = () => calls++;
  p.window.dispatchEvent(new Event("ping"));
  assert.equal(calls, 1);
  h.view().setInt32(16, 0, true);
  checked.remove(7, 16);
  assert.equal(h.view().getInt32(16, true), 0);
  assert.equal(h.listeners.size, 0);
  assert.equal(p.window.registrations.length, 0);
  p.window.dispatchEvent(new Event("ping"));
  assert.equal(calls, 1);
  assert.equal(h.calls.size, 0);
});

test("failed checked animation requests and cancellation preserve pending counts for retry", (t) => {
  const p = page(t);
  const h = packetHost();
  const checked = h.checked({ request(id) { h.frame(id); }, cancel(id) { h.cancelFrame(id); } });
  t.mock.method(globalThis, "requestAnimationFrame", () => { throw new Error("frame request denied"); }, { times: 1 });
  assert.equal(checked.request(8, 16), 0);
  assert.deepEqual(h.packet(h.view().getInt32(16, true)), ["Error", "Error", "frame request denied"]);
  assert.equal(h.pending, 0);
  assert.equal(h.frames.size, 0);
  assert.equal(p.frames.size, 0);
  h.view().setInt32(16, 0, true);
  checked.request(8, 16);
  assert.equal(h.pending, 1);
  assert.equal(h.frames.size, 1);
  assert.equal(p.frames.size, 1);
  t.mock.method(globalThis, "cancelAnimationFrame", () => { throw new Error("frame cancellation denied"); }, { times: 1 });
  assert.equal(checked.cancel(8, 16), 0);
  assert.deepEqual(h.packet(h.view().getInt32(16, true)), ["Error", "Error", "frame cancellation denied"]);
  assert.equal(h.pending, 1);
  assert.equal(h.frames.size, 1);
  assert.equal(p.frames.size, 1);
  h.view().setInt32(16, 0, true);
  checked.cancel(8, 16);
  assert.equal(h.view().getInt32(16, true), 0);
  assert.equal(h.pending, 0);
  assert.equal(h.frames.size, 0);
  assert.equal(p.frames.size, 0);
  checked.request(9, 16);
  const handle = h.frames.get(9).handle;
  const callback = p.frames.get(handle);
  p.frames.delete(handle);
  const times = [];
  h.exports.ferrits_dom_frame = (_call, time) => times.push(time);
  callback(15.5);
  assert.deepEqual(times, [15.5]);
  assert.equal(h.pending, 0);
  assert.equal(h.frames.size, 0);
  assert.equal(h.calls.size, 0);
});

test("runtime frames share owned registration and report relative display timestamps before a turn", (t) => {
  const p = page(t);
  const h = packetHost();
  const owner = h.openCanvas(100, 80, 1);
  owner.windowHandle = h.hold(owner);
  const calls = [];
  h.exports.ferrits_frame = (id, delta) => calls.push([id, delta]);
  h.turn = () => calls.push("turn");
  t.mock.method(performance, "now", () => 100);
  const api = h.ferrits();
  api.request_frame(7, 0, 16);
  api.request_frame(8, owner.windowHandle, 16);
  assert.equal(h.view().getInt32(16, true), 0);
  assert.equal(h.pending, 1);
  assert.equal(h.frames.get("runtime:8").owner, owner);
  assert.equal(h.frames.get("runtime:7").dom, false);
  for (const [handle, callback] of [...p.frames]) {
    p.frames.delete(handle);
    callback(96.25);
  }
  assert.deepEqual(calls, [[7, -3.75], "turn", [8, -3.75], "turn"]);
  assert.equal(h.pending, 0);
  assert.equal(h.frames.size, 0);
  assert.deepEqual(h.forgotten, []);
  h.closeCanvas(owner);
});

test("runtime cancellation removes failed requests and rejects stale callbacks after ID reuse", (t) => {
  const p = page(t);
  const h = packetHost();
  const calls = [];
  h.exports.ferrits_frame = id => calls.push(id);
  h.turn = () => {};
  const api = h.ferrits();
  t.mock.method(globalThis, "requestAnimationFrame", () => { throw new Error("runtime frame denied"); }, { times: 1 });
  assert.equal(api.request_frame(7, 0, 16), 0);
  assert.deepEqual(h.packet(h.view().getInt32(16, true)), ["Error", "Error", "runtime frame denied"]);
  assert.equal(h.pending, 0);
  assert.equal(h.frames.size, 0);
  h.view().setInt32(16, 0, true);
  api.request_frame(7, 0, 16);
  const old = h.frames.get("runtime:7");
  const stale = p.frames.get(old.handle);
  t.mock.method(globalThis, "cancelAnimationFrame", () => { throw new Error("runtime cancel denied"); }, { times: 1 });
  assert.equal(api.cancel_frame(7, 16), 0);
  assert.deepEqual(h.packet(h.view().getInt32(16, true)), ["Error", "Error", "runtime cancel denied"]);
  assert.equal(h.pending, 0);
  assert.equal(h.frames.size, 0);
  h.view().setInt32(16, 0, true);
  api.request_frame(7, 0, 16);
  const current = h.frames.get("runtime:7");
  assert.notEqual(current, old);
  stale(10);
  assert.deepEqual(calls, []);
  assert.equal(h.frames.get("runtime:7"), current);
  assert.equal(h.pending, 1);
  p.frames.get(current.handle)(20);
  assert.deepEqual(calls, [7]);
  assert.equal(h.pending, 0);
  api.request_frame(8, 0, 16);
  const cancelled = h.frames.get("runtime:8");
  api.cancel_frame(8, 16);
  api.cancel_frame(8, 16);
  assert.equal(p.frames.has(cancelled.handle), false);
  assert.equal(h.pending, 0);
  assert.equal(h.frames.size, 0);
  assert.deepEqual(h.forgotten, []);
});

test("window close and host finish remove runtime frames without forgetting DOM callback IDs", (t) => {
  const p = page(t);
  const h = packetHost();
  const owner = h.openCanvas(100, 80, 1);
  const peer = h.openCanvas(80, 60, 1);
  owner.windowHandle = h.hold(owner);
  peer.windowHandle = h.hold(peer);
  const api = h.ferrits();
  api.request_frame(1, owner.windowHandle, 16);
  api.request_frame(2, peer.windowHandle, 16);
  api.request_frame(3, 0, 16);
  h.frame(3);
  const stale = [...p.frames.values()];
  h.closeCanvas(owner);
  assert.equal(h.frames.has("runtime:1"), false);
  assert.equal(h.frames.has("runtime:2"), true);
  assert.equal(h.pending, 2);
  h.finish(0);
  assert.equal(h.pending, 0);
  assert.equal(h.frames.size, 0);
  assert.equal(p.frames.size, 0);
  assert.deepEqual(h.forgotten, [3]);
  for (const callback of stale) callback(20);
  assert.deepEqual(h.forgotten, [3]);
  assert.equal(h.pending, 0);
});

test("runtime frame requests reject closed or foreign owners without registration", (t) => {
  const p = page(t);
  const h = packetHost();
  const other = packetHost();
  const foreign = other.openCanvas(80, 60, 1);
  const api = h.ferrits();
  for (const handle of [999, h.hold(foreign)]) {
    h.view().setInt32(16, 0, true);
    assert.equal(api.request_frame(1, handle, 16), 0);
    assert.ok(h.view().getInt32(16, true) > 0);
    assert.equal(h.frames.size, 0);
    assert.equal(h.pending, 0);
  }
  const owner = h.openCanvas(100, 80, 1);
  const closed = h.hold(owner);
  h.closeCanvas(owner);
  assert.equal(api.request_frame(1, closed, 16), 0);
  assert.equal(p.frames.size, 0);
  other.closeCanvas(foreign);
});

test("promise rejection packets distinguish null and undefined from fulfillment without truncation", async () => {
  const long = { name: "Denied\0\nName", message: "salama\0\n" + "\u{10348}\u00e9".repeat(700) };
  for (const [reason, expected] of [[null, ["Error", "Error", "null"]], [undefined, ["Error", "Error", "undefined"]],
    [long, ["Error", long.name, long.message]]]) {
    const h = packetHost();
    const settled = [];
    h.exports.ferrits_dom_settle = (id, ok, value, number) => {
      settled.push({ id, ok, value, number, strings: ok === 0 ? h.packet(value) : null });
    };
    const id = h.promise(Promise.reject(reason), "str");
    assert.equal(h.pending, 1);
    await new Promise(setImmediate);
    assert.equal(h.pending, 0);
    assert.equal(settled.length, 1);
    assert.equal(settled[0].id, id);
    assert.equal(settled[0].ok, 0);
    assert.deepEqual(settled[0].strings, expected);
    assert.equal(h.exitCode, 0);
  }
  const h = packetHost();
  const settled = [];
  h.exports.ferrits_dom_settle = (...args) => settled.push(args);
  const id = h.promise(Promise.resolve(null), "str");
  await new Promise(setImmediate);
  assert.deepEqual(settled, [[id, 1, -1, 0]]);
  assert.equal(h.pending, 0);
});

test("error packets distinguish actual error classes from their display names", () => {
  const h = packetHost();
  const renamed = new TypeError("renamed type failure");
  renamed.name = "RangeError";
  const checked = h.checked({ fail(error) { throw error; } });
  for (const [error, expected] of [
    [new DOMException("text", "SyntaxError"), ["DOMException", "SyntaxError", "text"]],
    [renamed, ["TypeError", "RangeError", "renamed type failure"]],
    [new SyntaxError("syntax failure"), ["SyntaxError", "SyntaxError", "syntax failure"]],
  ]) {
    assert.equal(checked.fail(error, 16), 0);
    assert.deepEqual(h.packet(h.view().getInt32(16, true)), expected);
  }
});

test("throwing promise constructor and species accessors leave no pending registration", async () => {
  for (const species of [false, true]) {
    const h = packetHost();
    const settled = [];
    h.exports.ferrits_dom_settle = (...args) => settled.push(args);
    const promise = Promise.resolve(73);
    const failure = new Error(species ? "species lookup failed" : "constructor lookup failed");
    let reads = 0;
    Object.defineProperty(promise, "constructor", { get() {
      reads++;
      if (!species) throw failure;
      return reads === 1 ? Promise : { get [Symbol.species]() { throw failure; } };
    } });
    const checked = h.checked({ register() { return h.promise(promise, "num"); } });
    assert.equal(checked.register(16), 0);
    assert.deepEqual(h.packet(h.view().getInt32(16, true)), ["Error", "Error", failure.message]);
    assert.equal(reads, species ? 2 : 1);
    assert.equal(h.pending, 0);
    await new Promise(setImmediate);
    assert.equal(h.pending, 0);
    assert.deepEqual(settled, []);
    assert.equal(h.finished, false);
  }
});

test("native promise registration ignores an instance then override and settles asynchronously once", async () => {
  const h = packetHost();
  const settled = [];
  h.exports.ferrits_dom_settle = (...args) => settled.push(args);
  const promise = Promise.resolve(73);
  let overrides = 0;
  promise.then = fulfilled => { overrides++; fulfilled(999); throw new Error("instance then must not run"); };
  const id = h.promise(promise, "num");
  assert.equal(overrides, 0);
  assert.equal(h.pending, 1);
  assert.deepEqual(settled, []);
  await new Promise(setImmediate);
  assert.equal(overrides, 0);
  assert.deepEqual(settled, [[id, 1, 0, 73]]);
  assert.equal(h.pending, 0);
  assert.equal(h.exitCode, 0);
});

test("error constructor tags do not depend on mutable constructor names", () => {
  const h = packetHost();
  const descriptor = Object.getOwnPropertyDescriptor(TypeError, "name");
  try {
    Object.defineProperty(TypeError, "name", { ...descriptor, value: "RangeError" });
    assert.equal(TypeError.name, "RangeError");
    const failure = new TypeError("salama type failure");
    assert.equal(failure.name, "TypeError");
    const checked = h.checked({ fail() { throw failure; } });
    assert.equal(checked.fail(16), 0);
    assert.deepEqual(h.packet(h.view().getInt32(16, true)), ["TypeError", "TypeError", "salama type failure"]);
  } finally {
    Object.defineProperty(TypeError, "name", descriptor);
  }
});

test("typed windows keep independent handles and unbounded ordered event queues", async (t) => {
  page(t);
  const h = windowHost();
  const imports = h.windowImports();
  const first = h.windowOpen(101, 100, 80, "salama first", 2);
  const second = h.windowOpen(202, 60, 40, "salama second", 2);
  assert.notEqual(first, second);
  const a = h.value(first), b = h.value(second);
  assert.notEqual(a.canvas, b.canvas);
  assert.deepEqual(a.canvas.requests, []);
  assert.deepEqual(b.canvas.requests, []);
  assert.equal(a.canvas.getAttribute("aria-label"), "salama first");
  for (let i = 0; i < 4097; i++) {
    h.windowEvent(a, "pointerMove", { x: i + 0.25 });
    h.windowEvent(b, "textInput", { text: `salama ${i}` });
  }
  for (let i = 0; i < 4097; i++) {
    const next = readWindow(h, b);
    assert.equal(next.strings[3], `salama ${i}`);
    assert.equal(next.numbers[14], 202);
  }
  assert.equal(readWindow(h, b), null);
  for (let i = 0; i < 4097; i++) {
    const next = readWindow(h, a);
    assert.equal(next.strings[4], "pointerMove");
    assert.equal(next.numbers[15], i + 0.25);
    assert.equal(next.numbers[14], 101);
  }
  assert.equal(readWindow(h, a), null);
  assert.equal(a.events.length, 0);
  imports.window_close(first);
  assert.equal(h.value(first), null);
  assert.throws(() => imports.window_read(first, 64, 224), /closed/);
  h.windowEvent(b, "textInput", { text: "still open" });
  assert.equal(readWindow(h, b).strings[3], "still open");
  const ready = h.ready;
  h.windowEvent(a, "textInput", { text: "closed" });
  assert.equal(h.ready, ready);
  await Promise.resolve();
  assert.equal(h.finished, false);
  imports.window_close(second);
  assert.equal(h.value(second), null);
});

test("typed event wire preserves all numeric slots, signed IDs and string fields after growth", (t) => {
  page(t);
  t.mock.method(performance, "now", () => 1000);
  const h = windowHost();
  const owner = h.value(h.windowOpen(101, 100, 80, "salama packet", 0));
  h.windowEvent(owner, "penMove", { button: 2, buttons: 3, candidateHorizontal: true,
    candidateIndex: 1, deltaX: 1.5, deltaY: -2.25, height: 80.5, length: 3,
    modifiers: 63, pressure: 0.625, repeat: true, start: 2, timeStamp: 900,
    width: 100.25, x: 12.5, y: -4.25, deviceId: 9007199254740993n, pointerId: -1n,
    code: "KeyA", deltaUnit: "pixel", key: "\u00e9", text: "salama\0\n\u{10348}",
    candidates: ["one", "\u{10348}"] });
  const old = h.memory.buffer;
  h.exports.ferrits_dom_room = () => { h.memory.grow(1); h.room = 65536; return h.room; };
  const actual = readWindow(h, owner);
  assert.equal(old.byteLength, 0);
  assert.deepEqual(actual.strings, ["KeyA", "pixel", "\u00e9", "salama\0\n\u{10348}", "penMove", "one", "\u{10348}"]);
  assert.deepEqual(actual.numbers, [2, 3, 1, 1, 1.5, -2.25, 80.5, 3, 63, 0.625, 1, 2, -100, 100.25, 101, 12.5, -4.25]);
  assert.deepEqual(actual.ids, [9007199254740993n, -1n]);
  assert.equal(readWindow(h, owner), null);
  h.closeCanvas(owner);
});

test("typed window controls report unsupported actions and require focusable visible text input", (t) => {
  const p = page(t);
  const h = windowHost();
  assert.throws(() => h.windowOpen(1, 100, 80, "topmost", 16), { name: "NotSupportedError" });
  assert.equal(h.canvases.size, 0);
  const handle = h.windowOpen(2, 100, 80, "salama hidden", 0);
  const owner = h.value(handle), imports = h.windowImports();
  assert.equal(imports.window_flags(handle) & 1, 0);
  for (const op of [3, 4, 5, 7, 8, 9]) {
    assert.throws(() => imports.window_action(handle, op, 1, 2), { name: "NotSupportedError" });
  }
  assert.throws(() => h.windowText(owner, true, 0, 0, 10, 10, 0), { name: "InvalidStateError" });
  imports.window_action(handle, 1, 1, 0);
  assert.equal(imports.window_flags(handle) & 1, 1);
  imports.window_action(handle, 2, 0, 0);
  assert.equal(p.document.activeElement, owner.canvas);
  assert.equal(imports.window_flags(handle) & 2, 2);
  imports.window_action(handle, 10, 0.5, 0);
  assert.equal(owner.canvas.style.opacity, "0.5");
  const noFocus = h.value(h.windowOpen(3, 60, 40, "salama nonfocusable", 2 | 32));
  assert.equal(noFocus.canvas.tabIndex, -1);
  assert.throws(() => h.windowAction(noFocus, 2, 0, 0), { name: "InvalidStateError" });
  assert.throws(() => h.windowText(noFocus, true, 0, 0, 1, 1, 0), { name: "InvalidStateError" });
  h.closeCanvas(noFocus);
  h.closeCanvas(owner);
});

test("typed window capabilities reflect current browser APIs and validate ownership", (t) => {
  const p = page(t), h = windowHost();
  const imports = h.windowImports(), checked = h.checked(imports);
  const first = h.windowOpen(1, 100, 80, "Salama capabilities", 0);
  const second = h.windowOpen(2, 100, 80, "Salama peer", 0);
  const a = h.value(first), b = h.value(second);
  const flags = handle => {
    const mask = imports.window_capabilities(handle);
    assert.equal(mask >>> 22, 0);
    return Array.from({ length: 11 }, (_, i) => (mask >>> (i * 2)) & 3);
  };
  const length = checked.window_backend(first, 16);
  assert.equal(h.text(h.room, length), "browser");
  assert.equal(h.view().getInt32(16, true), 0);
  assert.deepEqual(flags(first), [0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]);
  p.document.fullscreenEnabled = true;
  assert.equal(flags(first)[6], 0);
  a.canvas.requestFullscreen = () => Promise.resolve();
  a.canvas.requestPointerLock = () => Promise.resolve();
  p.navigator.clipboard = { readText() {}, writeText() {} };
  assert.deepEqual(flags(first), [0, 0, 0, 0, 0, 1, 2, 2, 2, 2, 1]);
  assert.deepEqual(flags(second), [0, 0, 0, 0, 0, 1, 0, 0, 2, 2, 1]);
  p.document.fullscreenEnabled = false;
  a.canvas.requestPointerLock = undefined;
  p.navigator.clipboard.writeText = undefined;
  assert.deepEqual(flags(first), [0, 0, 0, 0, 0, 1, 0, 0, 2, 0, 1]);
  p.navigator.clipboard = undefined;
  assert.equal(flags(first)[8], 0);
  const foreign = windowHost();
  const borrowed = foreign.hold(a);
  assert.throws(() => foreign.windowImports().window_backend(borrowed), /closed/);
  foreign.release(borrowed);
  h.closeCanvas(a);
  assert.equal(checked.window_capabilities(first, 16), 0);
  assert.deepEqual(h.packet(h.view().getInt32(16, true)).slice(0, 2), ["Error", "Error"]);
  assert.throws(() => imports.window_backend(first), /closed/);
  assert.throws(() => imports.window_capabilities(0), /closed/);
  assert.equal(h.pending, 0);
  h.closeCanvas(b);
});

test("typed window cursor keywords change only their owning canvas", (t) => {
  page(t);
  const h = windowHost(), imports = h.windowImports(), checked = h.checked(imports);
  const first = h.windowOpen(1, 100, 80, "Salama cursor", 0);
  const second = h.windowOpen(2, 100, 80, "Salama peer", 0);
  const a = h.value(first), b = h.value(second);
  const write = value => {
    const bytes = new TextEncoder().encode(value);
    h.bytes().set(bytes, 256);
    return bytes.length;
  };
  imports.window_cursor(second, 256, write("pointer"));
  for (const cursor of ["default", "text", "wait", "crosshair", "progress", "nwse-resize", "nesw-resize",
    "ew-resize", "ns-resize", "move", "not-allowed", "pointer", "nw-resize", "n-resize", "ne-resize",
    "e-resize", "se-resize", "s-resize", "sw-resize", "w-resize", "none"]) {
    imports.window_cursor(first, 256, write(cursor));
    assert.equal(a.canvas.style.cursor, cursor);
    assert.equal(b.canvas.style.cursor, "pointer");
  }
  for (const invalid of ["", "auto", "Pointer", "pointer ", "pointer\0", "url(example.com/cursor), auto"]) {
    assert.equal(checked.window_cursor(first, 256, write(invalid), 16), 0);
    assert.deepEqual(h.packet(h.view().getInt32(16, true)).slice(0, 2), ["RangeError", "RangeError"]);
    assert.equal(a.canvas.style.cursor, "none");
  }
  h.closeCanvas(a);
  assert.throws(() => imports.window_cursor(first, 256, write("default")), /closed/);
  assert.equal(b.canvas.style.cursor, "pointer");
  h.closeCanvas(b);
  assert.equal(h.canvases.size, 0);
  assert.equal(h.listeners.size, 0);
});

test("typed browser monitor metadata distinguishes unavailable coordinates and survives memory growth", (t) => {
  const p = page(t), h = windowHost();
  const imports = h.windowImports(), checked = h.checked(imports);
  const handle = h.windowOpen(1, 100, 80, "Salama monitor", 0);
  p.window.devicePixelRatio = 1.5;
  const read = () => {
    const length = imports.window_monitor(handle, 64);
    assert.equal(length, 0);
    assert.equal(h.text(h.room, length), "");
    return Array.from({ length: 14 }, (_, i) => h.view().getFloat64(64 + i * 8, true));
  };
  assert.deepEqual(read(), [0, 0, 0, 1920, 1080, 0, 0, 0, 0, 1.5, 0, 1, 0, 0]);
  Object.assign(screen, { left: -1920, top: 120, availLeft: -1920, availTop: 150, availWidth: 1920, availHeight: 1050 });
  const old = h.memory.buffer;
  h.exports.ferrits_dom_room = () => { h.memory.grow(1); h.room = 65536; return h.room; };
  assert.deepEqual(read(), [0, -1920, 120, 1920, 1080, -1920, 150, 1920, 1050, 1.5, 0, 1, 1, 1]);
  assert.equal(old.byteLength, 0);
  Object.assign(screen, { left: Infinity, availHeight: NaN });
  assert.deepEqual(read(), [0, 0, 0, 1920, 1080, 0, 0, 0, 0, 1.5, 0, 1, 0, 0]);
  for (const absent of [undefined, null, {}]) {
    globalThis.screen = absent;
    assert.equal(checked.window_monitor(handle, 64, 16), 0);
    assert.deepEqual(h.packet(h.view().getInt32(16, true)).slice(0, 2), ["DOMException", "NotSupportedError"]);
  }
  h.closeCanvas(h.value(handle));
  assert.throws(() => imports.window_monitor(handle, 64), /closed/);
  assert.equal(h.canvases.size, 0);
  assert.equal(h.pending, 0);
});

test("typed window close and unref clean observers, owned listeners, captures and text sinks", async (t) => {
  const p = page(t);
  const h = windowHost();
  const imports = h.windowImports();
  const first = h.windowOpen(1, 100, 80, "salama owned", 2);
  const second = h.windowOpen(2, 60, 40, "salama peer", 2);
  const a = h.value(first), b = h.value(second);
  h.windowText(a, true, 0, 0, 10, 10, 0);
  const input = a.textInput;
  a.canvas.dispatchEvent(event("pointerdown", { pointerId: 9, pointerType: "mouse", button: 0,
    buttons: 1, pressure: 0.5, clientX: 3, clientY: 4, movementX: 0, movementY: 0 }));
  a.canvas.setPointerCapture(9);
  assert.equal(a.pointers.has(9), true);
  const ready = h.ready;
  imports.window_close(first);
  assert.equal(a.resizeObserver.disconnected, 1);
  assert.equal(a.resizeObserver.targets.size, 0);
  assert.equal(a.canvas.captures.size, 0);
  assert.deepEqual(a.canvas.releasedCaptures, [9]);
  assert.equal(a.pointers.size, 0);
  assert.equal(input.removed, 1);
  assert.equal(input.registrations.length, 0);
  assert.equal(a.canvas.registrations.length, 0);
  assert.equal([...h.listeners.values()].some(listener => listener.owner === a), false);
  a.resizeObserver.callback([{ target: a.canvas, contentRect: { width: 333, height: 444 } }]);
  assert.equal(h.ready, ready);
  assert.equal(a.events.length, 0);
  assert.equal(b.closed, false);
  await Promise.resolve();
  imports.window_ref(second, 0);
  imports.window_ref(second, 1);
  h.schedule(-1);
  assert.equal(h.finished, false);
  imports.window_ref(second, 0);
  h.schedule(-1);
  assert.equal(h.exitCode, 0);
  assert.equal(b.closed, true);
  assert.equal(b.resizeObserver.disconnected, 1);
  assert.equal(h.value(second), null);
  assert.equal(h.listeners.size, 0);
  assert.equal(p.nodes.size, 0);
  assert.ok(p.media.every(query => query.registrations.length === 0));
  assert.deepEqual(h.forgotten, []);
});

test("typed window text input commits composition once without suppressing later identical text", (t) => {
  const p = page(t);
  const h = windowHost();
  const handle = h.windowOpen(1, 100, 80, "salama text", 2);
  const owner = h.value(handle);
  owner.canvas.rect = { left: 10, top: 20, width: 200, height: 160 };
  h.windowText(owner, true, 2, 3, 20, 10, 4);
  const input = owner.textInput;
  assert.equal(input.tagName, "TEXTAREA");
  assert.equal(input.parentNode, owner.canvas.parentNode);
  assert.equal(input.style.left, "22px");
  assert.equal(input.style.top, "26px");
  assert.equal(input.style.width, "40px");
  assert.equal(input.style.height, "20px");
  assert.equal(p.document.activeElement, input);
  const count = h.listeners.size;
  const text = "\u00e9\u{10348}";
  input.dispatchEvent(event("compositionstart", { data: "" }));
  input.value = text;
  input.dispatchEvent(event("compositionupdate", { data: text }));
  input.dispatchEvent(event("input", { data: text, isComposing: true }));
  const composing = drainWindow(h, owner);
  assert.deepEqual(composing.map(e => [e.strings[4], e.strings[3]]), [["composition", ""], ["composition", text]]);
  input.dispatchEvent(event("compositionend", { data: text }));
  assert.equal(input.value, "");
  input.dispatchEvent(event("input", { data: text, isComposing: false }));
  const committed = drainWindow(h, owner);
  assert.deepEqual(committed.map(e => [e.strings[4], e.strings[3]]), [["composition", ""], ["textInput", text]]);
  input.value = text;
  input.dispatchEvent(event("input", { data: text, isComposing: false }));
  assert.equal(readWindow(h, owner).strings[3], text);
  input.value = "salama pasted\n\u{10348}";
  input.dispatchEvent(event("input", { data: null, inputType: "insertFromPaste", isComposing: false }));
  assert.equal(readWindow(h, owner).strings[3], "salama pasted\n\u{10348}");
  h.windowText(owner, false, 0, 0, 0, 0, 0);
  assert.equal(input.hidden, true);
  assert.equal(p.document.activeElement, owner.canvas);
  input.value = "ignored";
  input.dispatchEvent(event("input", { data: "ignored", isComposing: false }));
  assert.equal(readWindow(h, owner), null);
  for (let i = 0; i < 3; i++) {
    h.windowText(owner, true, 0, 0, 1, 1, 0);
    assert.equal(owner.textInput, input);
    assert.equal(h.listeners.size, count);
    h.windowText(owner, false, 0, 0, 0, 0, 0);
  }
  h.closeCanvas(owner);
  assert.equal(input.removed, 1);
  assert.equal(input.registrations.length, 0);
});

test("typed pointers retain chords through capture loss and stop outside delivery after cancellation", (t) => {
  const p = page(t);
  const h = windowHost();
  const owner = h.value(h.windowOpen(1, 100, 80, "salama pointer", 2));
  const peer = h.value(h.windowOpen(2, 60, 40, "salama pointer peer", 2));
  owner.canvas.rect = { left: 10.25, top: 20.5, width: 200, height: 160 };
  const fields = { pointerId: 7, pointerType: "mouse", clientX: 20.75, clientY: 31,
    movementX: 1.25, movementY: -0.5, pressure: 0.625 };
  owner.canvas.dispatchEvent(event("pointerdown", { ...fields, button: 0, buttons: 1 }));
  owner.canvas.dispatchEvent(event("pointermove", { ...fields, button: 2, buttons: 3 }));
  owner.canvas.dispatchEvent(event("pointermove", { ...fields, button: 0, buttons: 2 }));
  owner.canvas.dispatchEvent(event("lostpointercapture", fields));
  assert.equal(owner.pointers.get(7).buttons, 2);
  p.window.dispatchEvent(event("pointermove", { ...fields, button: -1, buttons: 2 }));
  p.window.dispatchEvent(event("pointercancel", { ...fields, button: -1, buttons: 0 }));
  assert.equal(owner.pointers.has(7), false);
  p.window.dispatchEvent(event("pointermove", { ...fields, button: -1, buttons: 0 }));
  p.window.dispatchEvent(event("pointerup", { ...fields, button: 2, buttons: 0 }));
  const events = drainWindow(h, owner);
  assert.deepEqual(events.map(e => e.strings[4]), ["pointerDown", "pointerDown", "pointerMove", "pointerUp",
    "pointerMove", "pointerCaptureLost", "pointerMove", "pointerCancel"]);
  assert.deepEqual(events.slice(0, 5).map(e => e.numbers[0]), [0, 2, 2, 0, 0]);
  assert.ok(events.every(e => e.numbers[15] === 5.25 && e.numbers[16] === 5.25));
  assert.ok(events.every(e => e.ids[1] === 7n));
  assert.equal(readWindow(h, peer), null);
  h.closeCanvas(owner);
  h.closeCanvas(peer);
});

test("typed clipboard promises retain named browser failures and release pending work", async (t) => {
  const p = page(t);
  const h = windowHost();
  const handle = h.windowOpen(1, 100, 80, "salama clipboard", 2);
  const imports = h.windowImports();
  const settled = [];
  h.exports.ferrits_dom_settle = (id, ok, value, number) => settled.push({ id, ok, number,
    value: ok === 0 ? h.packet(value) : new TextDecoder().decode(new Uint8Array(h.memory.buffer, h.room, value)) });
  p.navigator.clipboard = { readText: () => Promise.reject(new DOMException("read denied", "NotAllowedError")) };
  const denied = imports.window_clipboard(handle, 0, -1);
  assert.equal(h.pending, 1);
  await new Promise(setImmediate);
  assert.deepEqual(settled.pop(), { id: denied, ok: 0, number: 0, value: ["DOMException", "NotAllowedError", "read denied"] });
  assert.equal(h.pending, 0);
  const text = "salama\0\u00e9";
  const bytes = new TextEncoder().encode(text);
  h.bytes().set(bytes, 512);
  let written;
  p.navigator.clipboard.writeText = value => { written = value; throw new DOMException("write denied", "SecurityError"); };
  const blocked = imports.window_clipboard(handle, 512, bytes.length);
  await new Promise(setImmediate);
  assert.equal(written, text);
  assert.deepEqual(settled.pop(), { id: blocked, ok: 0, number: 0, value: ["DOMException", "SecurityError", "write denied"] });
  assert.equal(h.pending, 0);
  p.navigator.clipboard = undefined;
  const missing = imports.window_clipboard(handle, 0, -1);
  await new Promise(setImmediate);
  assert.deepEqual(settled.pop(), { id: missing, ok: 0, number: 0,
    value: ["DOMException", "NotSupportedError", "clipboard access is unavailable"] });
  p.navigator.clipboard = { readText: async () => text };
  const read = imports.window_clipboard(handle, 0, -1);
  await new Promise(setImmediate);
  assert.deepEqual(settled.pop(), { id: read, ok: 1, number: 0, value: text });
  assert.equal(h.pending, 0);
  assert.equal(h.finished, false);
  imports.window_close(handle);
});

test("typed window resize observers honor device pixels and rearm DPR listeners", (t) => {
  const p = page(t);
  const h = windowHost();
  const owner = h.value(h.windowOpen(1, 100, 80, "salama dpi", 4));
  const first = p.media.at(-1);
  assert.equal(first.media, "(resolution: 1dppx)");
  p.window.devicePixelRatio = 2;
  first.dispatchEvent(new Event("change"));
  assert.equal(first.registrations.length, 0);
  assert.equal(p.media.at(-1).media, "(resolution: 2dppx)");
  assert.equal(owner.canvas.width, 200);
  assert.equal(owner.canvas.height, 160);
  assert.deepEqual(drainWindow(h, owner).map(e => [e.strings[4], e.numbers[13], e.numbers[6]]),
    [["scaleChanged", 2, 0], ["pixelSizeChanged", 200, 160]]);
  owner.canvas.style.writingMode = "vertical-rl";
  owner.resizeObserver.deliver(owner.canvas, 100.25, 80.5, { inlineSize: 321, blockSize: 201 });
  assert.deepEqual(drainWindow(h, owner).map(e => [e.strings[4], e.numbers[13], e.numbers[6]]),
    [["resized", 100.25, 80.5], ["pixelSizeChanged", 201, 321]]);
  assert.equal(owner.canvas.width, 201);
  assert.equal(owner.canvas.height, 321);
  h.windowSize(owner, owner.width, owner.height);
  p.window.dispatchEvent(new Event("resize"));
  assert.equal(owner.canvas.width, 201);
  assert.equal(owner.canvas.height, 321);
  assert.equal(readWindow(h, owner), null);
  h.closeCanvas(owner);
  assert.ok(p.media.every(query => query.registrations.length === 0));
  assert.equal(owner.resizeObserver.disconnected, 1);
});

test("typed pointer and focus requests preserve an enabled text sink", (t) => {
  const p = page(t);
  const h = windowHost();
  const owner = h.value(h.windowOpen(1, 100, 80, "salama typing", 2));
  h.windowText(owner, true, 0, 0, 20, 10, 0);
  const input = owner.textInput;
  owner.canvas.focus();
  owner.canvas.dispatchEvent(event("pointerdown", { pointerId: 7, pointerType: "mouse",
    button: 0, buttons: 1, clientX: 2, clientY: 3, pressure: 0.5 }));
  assert.equal(p.document.activeElement, input);
  assert.equal(owner.textEnabled, true);
  input.value = "after click";
  input.dispatchEvent(event("input", { data: "after click", isComposing: false }));
  assert.deepEqual(drainWindow(h, owner).filter(e => e.strings[4] === "textInput").map(e => e.strings[3]), ["after click"]);
  owner.canvas.focus();
  h.windowAction(owner, 2, 0, 0);
  assert.equal(p.document.activeElement, input);
  input.value = "after focus";
  input.dispatchEvent(event("input", { data: "after focus", isComposing: false }));
  assert.equal(readWindow(h, owner).strings[3], "after focus");
  assert.equal(h.frames.size, 1);
  h.closeCanvas(owner);
  assert.equal(p.frames.size, 0);
});

test("typed pointer deltas and positions share nonuniform logical-coordinate scaling", (t) => {
  page(t);
  const h = windowHost();
  const owner = h.value(h.windowOpen(1, 100, 80, "salama scaling", 2));
  owner.canvas.rect = { left: 10.25, top: 20.5, width: 200, height: 40 };
  owner.canvas.dispatchEvent(event("pointermove", { pointerId: 5, pointerType: "mouse",
    button: -1, buttons: 0, clientX: 23.75, clientY: 24.25, movementX: 3.5, movementY: -1.25 }));
  const actual = readWindow(h, owner);
  assert.equal(actual.strings[4], "pointerMove");
  assert.equal(actual.strings[1], "pixel");
  assert.deepEqual(actual.numbers.slice(4, 6), [1.75, -2.5]);
  assert.deepEqual(actual.numbers.slice(15, 17), [6.75, 7.5]);
  assert.equal(readWindow(h, owner), null);
  h.closeCanvas(owner);
});

test("a zero-button pointer move ends a gesture and does not repeat its release", (t) => {
  const p = page(t);
  const h = windowHost();
  const owner = h.value(h.windowOpen(1, 100, 80, "salama release", 2));
  const fields = { pointerId: 7, pointerType: "mouse", clientX: 4.5, clientY: 6.25 };
  owner.canvas.dispatchEvent(event("pointerdown", { ...fields, button: 0, buttons: 1 }));
  owner.canvas.dispatchEvent(event("pointermove", { ...fields, button: -1, buttons: 0 }));
  assert.equal(owner.pointers.has(7), false);
  owner.canvas.dispatchEvent(event("pointermove", { ...fields, button: -1, buttons: 0 }));
  p.window.dispatchEvent(event("pointermove", { ...fields, button: -1, buttons: 0 }));
  const events = drainWindow(h, owner);
  assert.deepEqual(events.map(e => e.strings[4]), ["pointerDown", "pointerUp", "pointerMove", "pointerMove"]);
  assert.equal(events.filter(e => e.strings[4] === "pointerUp").length, 1);
  assert.equal(events[1].numbers[0], 0);
  h.closeCanvas(owner);
});

test("typed readiness and loop wakes are deferred and coalesced outside active imports", async (t) => {
  page(t);
  const h = windowHost();
  const a = h.value(h.windowOpen(1, 100, 80, "salama import", 2));
  const b = h.value(h.windowOpen(2, 60, 40, "salama import peer", 2));
  const calls = [];
  let wakes = 0;
  h.exports.ferrits_window_ready = () => calls.push("ready");
  h.exports.ferrits_turn = () => { calls.push("turn"); return -1; };
  h.wake = () => wakes++;
  h.depth = 1;
  const entries = h.entries;
  a.canvas.dispatchEvent(event("keydown", { code: "KeyA", key: "a" }));
  b.canvas.dispatchEvent(event("keyup", { code: "KeyB", key: "b" }));
  h.windowEvent(a, "textInput", { text: "salama" });
  assert.equal(h.depth, 1);
  assert.equal(h.entries, entries);
  assert.deepEqual(calls, []);
  assert.equal(wakes, 0);
  h.depth = 0;
  await Promise.resolve();
  assert.deepEqual(calls, ["ready", "turn"]);
  assert.equal(wakes, 1);
  assert.equal(a.events.length, 2);
  assert.equal(b.events.length, 1);
  h.windowEvent(a, "textInput", { text: "next" });
  h.windowEvent(b, "textInput", { text: "turn" });
  assert.deepEqual(calls, ["ready", "turn"]);
  await Promise.resolve();
  assert.deepEqual(calls, ["ready", "turn", "ready", "turn"]);
  assert.equal(wakes, 2);
  h.closeCanvas(a);
  h.closeCanvas(b);
});

test("the text caret follows geometry on one owned frame and cancels on stop or close", (t) => {
  const p = page(t);
  const h = windowHost();
  const owner = h.value(h.windowOpen(1, 100, 80, "salama caret", 2 | 4));
  owner.canvas.rect = { left: 10, top: 20, width: 200, height: 160 };
  h.windowText(owner, true, 2, 3, 20, 10, 4);
  const input = owner.textInput;
  const listeners = h.listeners.size;
  const first = owner.caretFrame;
  const frame = h.frames.get(first);
  assert.equal(frame.owner, owner);
  assert.equal(h.pending, 0);
  assert.equal(p.frames.size, 1);
  h.windowText(owner, true, 2, 3, 20, 10, 4);
  assert.equal(owner.caretFrame, first);
  assert.equal(h.frames.size, 1);
  assert.equal(h.listeners.size, listeners);
  owner.canvas.rect = { left: 30, top: 40, width: 150, height: 40 };
  p.window.devicePixelRatio = 2;
  h.windowSize(owner, owner.width, owner.height);
  assert.equal(input.style.left, "22px");
  const callback = p.frames.get(frame.handle);
  p.frames.delete(frame.handle);
  callback(16.5);
  assert.equal(input.style.left, "39px");
  assert.equal(input.style.top, "41.5px");
  assert.equal(input.style.width, "30px");
  assert.equal(input.style.height, "5px");
  assert.notEqual(owner.caretFrame, first);
  assert.equal(h.frames.has(first), false);
  assert.equal(h.frames.size, 1);
  assert.equal(p.frames.size, 1);
  assert.equal(h.pending, 0);
  h.windowText(owner, false, 0, 0, 0, 0, 0);
  assert.equal(owner.caretFrame, undefined);
  assert.equal(h.frames.size, 0);
  assert.equal(p.frames.size, 0);
  h.windowText(owner, true, 2, 3, 20, 10, 4);
  assert.equal(owner.textInput, input);
  assert.equal(h.frames.size, 1);
  assert.equal(h.listeners.size, listeners);
  h.closeCanvas(owner);
  assert.equal(h.frames.size, 0);
  assert.equal(p.frames.size, 0);
  assert.equal(h.pending, 0);
  assert.equal(input.removed, 1);
});

test("caret frames do not keep an unreferenced window alive", (t) => {
  const p = page(t);
  const h = windowHost();
  const handle = h.windowOpen(1, 100, 80, "salama unref caret", 2);
  const owner = h.value(handle);
  h.windowText(owner, true, 0, 0, 10, 10, 0);
  assert.equal(h.pending, 0);
  assert.equal(h.frames.size, 1);
  h.windowImports().window_ref(handle, 0);
  h.schedule(-1);
  assert.equal(h.exitCode, 0);
  assert.equal(owner.closed, true);
  assert.equal(h.frames.size, 0);
  assert.equal(p.frames.size, 0);
  assert.deepEqual(h.forgotten, []);
});

test("detached canvases refuse text input without partially creating a sink", (t) => {
  const p = page(t);
  const h = windowHost();
  const owner = h.value(h.windowOpen(1, 100, 80, "salama detached", 2));
  const listeners = h.listeners.size;
  owner.canvas.remove();
  assert.throws(() => h.windowText(owner, true, 0, 0, 10, 10, 0), { name: "InvalidStateError" });
  assert.equal(owner.textInput, undefined);
  assert.equal(h.listeners.size, listeners);
  assert.equal(h.frames.size, 0);
  p.document.body.append(owner.canvas);
  h.windowText(owner, true, 0, 0, 10, 10, 0);
  assert.equal(owner.textInput.isConnected, true);
  h.closeCanvas(owner);
});

test("typed file drops preserve FileList order and isolate sanitized VFS paths", async (t) => {
  page(t);
  const h = windowHost();
  const owner = h.value(h.windowOpen(17, 100, 80, "salama drop", 2));
  const peer = h.value(h.windowOpen(23, 60, 40, "salama drop peer", 2));
  let resolveFirst;
  const first = new Promise(resolve => { resolveFirst = resolve; });
  const names = ["same.txt", "same.txt", "../salama\\file.txt", ".", "..", ""];
  const files = names.map((name, index) => ({ name,
    arrayBuffer: () => index === 0 ? first : Promise.resolve(new Uint8Array([index + 1]).buffer) }));
  owner.canvas.dispatchEvent(event("drop", { clientX: 12.5, clientY: 8.25,
    dataTransfer: { files, getData: type => type === "text/plain" ? "salama text" : "" } }));
  assert.equal(h.pending, 0);
  await new Promise(setImmediate);
  assert.deepEqual(drainWindow(h, owner).map(e => [e.strings[4], e.strings[3]]),
    [["dropBegin", ""], ["dropText", "salama text"]]);
  assert.equal(h.root.entries.has("drop"), false);
  resolveFirst(new Uint8Array([1]).buffer);
  await new Promise(setImmediate);
  const paths = ["same.txt", "same.txt", ".._salama_file.txt", "_.", "_..", "unnamed"]
    .map((name, index) => `/drop/17/1/${index}/${name}`);
  const delivered = drainWindow(h, owner);
  assert.deepEqual(delivered.map(e => e.strings[4]), [...files.map(() => "dropFile"), "dropComplete"]);
  assert.deepEqual(delivered.slice(0, -1).map(e => e.strings[3]), paths);
  assert.ok(delivered.every(e => e.numbers[15] === 12.5 && e.numbers[16] === 8.25));
  const contents = path => {
    let node = h.root;
    for (const segment of path.split("/").filter(Boolean)) node = node.entries.get(segment);
    assert.equal(node.kind, "file");
    return Array.from(node.data.slice(0, node.size));
  };
  paths.forEach((path, index) => assert.deepEqual(contents(path), [index + 1]));
  for (const [target, byte] of [[owner, 9], [peer, 8]]) {
    target.canvas.dispatchEvent(event("drop", { clientX: 0, clientY: 0,
      dataTransfer: { files: [{ name: "same.txt", arrayBuffer: async () => new Uint8Array([byte]).buffer }], getData: () => "" } }));
  }
  await new Promise(setImmediate);
  const next = drainWindow(h, owner), other = drainWindow(h, peer);
  assert.deepEqual(next.map(e => e.strings[4]), ["dropBegin", "dropFile", "dropComplete"]);
  assert.deepEqual(other.map(e => e.strings[4]), ["dropBegin", "dropFile", "dropComplete"]);
  assert.equal(next[1].strings[3], "/drop/17/2/0/same.txt");
  assert.equal(other[1].strings[3], "/drop/23/1/0/same.txt");
  assert.deepEqual(contents(paths[0]), [1]);
  assert.deepEqual(contents(next[1].strings[3]), [9]);
  assert.deepEqual(contents(other[1].strings[3]), [8]);
  assert.equal(h.pending, 0);
  h.closeCanvas(owner);
  h.closeCanvas(peer);
});

test("typed drop completion after close neither writes nor queues events or holds the host alive", async (t) => {
  page(t);
  for (const keepPeer of [false, true]) {
    for (const fail of [false, true]) {
      const h = windowHost();
      const owner = h.value(h.windowOpen(1, 100, 80, "salama late drop", 2));
      const peer = keepPeer ? h.value(h.windowOpen(2, 60, 40, "salama drop keeper", 2)) : null;
      let settle;
      const bytes = new Promise((resolve, reject) => { settle = fail ? reject : resolve; });
      owner.canvas.dispatchEvent(event("drop", { clientX: 0, clientY: 0,
        dataTransfer: { files: [{ name: "salama.bin", arrayBuffer: () => bytes }], getData: () => "" } }));
      assert.equal(h.pending, 0);
      await Promise.resolve();
      assert.equal(readWindow(h, owner).strings[4], "dropBegin");
      const ready = h.ready;
      h.closeCanvas(owner);
      h.schedule(-1);
      assert.equal(h.finished, !keepPeer);
      settle(fail ? new Error("late read failed") : new Uint8Array([1, 2]).buffer);
      await new Promise(setImmediate);
      assert.equal(h.pending, 0);
      assert.equal(h.ready, ready);
      assert.equal(owner.events.length, 0);
      assert.equal(h.root.entries.has("drop"), false);
      assert.equal(h.finished, !keepPeer);
      if (peer) {
        assert.equal(readWindow(h, peer), null);
        h.closeCanvas(peer);
      } else assert.equal(h.exitCode, 0);
    }
  }
});

test("a failed typed file read reports dropError then dropComplete without partial files", async (t) => {
  page(t);
  const h = windowHost();
  const owner = h.value(h.windowOpen(1, 100, 80, "salama rejected drop", 2));
  owner.canvas.dispatchEvent(event("drop", { clientX: 3.25, clientY: 4.5,
    dataTransfer: { getData: type => type === "text/plain" ? "text survived" : "", files: [
      { name: "good.bin", arrayBuffer: async () => new Uint8Array([1]).buffer },
      { name: "bad.bin", arrayBuffer: async () => { throw new DOMException("salama file denied", "NotReadableError"); } },
    ] } }));
  assert.equal(h.pending, 0);
  await new Promise(setImmediate);
  const events = drainWindow(h, owner);
  assert.deepEqual(events.map(e => e.strings[4]), ["dropBegin", "dropText", "dropError", "dropComplete"]);
  assert.equal(events[1].strings[3], "text survived");
  assert.equal(events[2].strings[2], "NotReadableError");
  assert.equal(events[2].strings[3], "salama file denied");
  assert.ok(events.slice(1).every(e => e.numbers[15] === 3.25 && e.numbers[16] === 4.5));
  assert.equal(h.root.entries.has("drop"), false);
  assert.equal(h.pending, 0);
  assert.equal(h.finished, false);
  h.closeCanvas(owner);
});
