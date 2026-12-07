// The page half of a `wasm32-browser` build.
//
// The module is the same preview 1 module a WASI runtime would run; what
// differs is who answers its imports. This file is that host, in six parts,
// and each is written against what the runtime and raylib actually reach for
// rather than against what a page could offer in general.
//
//   WASI      the streams, the clocks, random bytes, the arguments and the
//             environment, and a file system in memory: what a program
//             writes it can read back, for as long as the page lives
//   the loop  `tsllvm_turn` runs one turn and answers when the next is due,
//             which becomes a `setTimeout`; a frame is `requestAnimationFrame`
//             settling the promise `frameGap` handed out; nothing ever waits
//   window    the canvas, its events written into raylib through exports,
//             and the few things a window can be asked to do
//   fetch     the page's own, with the request crossing in pieces and the
//             response coming back through exports as it arrives
//   audio     raudio's device: a Web Audio context with a worklet in it that
//             asks the page for samples, which `tsllvm_audio_pull` mixes
//   gl        the 94 GL functions rlgl calls, over a WebGL 2 context, with
//             objects in a table since WebGL hands out objects and GL hands
//             out integers
//
// What the program writes goes to the console and, where the page was
// served by `tsllvm run`, back to it, so a terminal sees what it would see
// from the native build. `docs/design/wasm.md` is the design.

// What one suspended activation's shadow stack holds, and how many of them
// the page will hand out: the C runtime's address-taken locals are all that
// is on a stack here, and a program with more nested waits than this at once
// is told so by name rather than given a stack another is using.
const STACK_BYTES = 1 << 20;
const STACKS = 8;
const CANVAS_OWNER = Symbol.for("tsllvm.canvas.owner");
const CANVAS_TRANSITIONS = Symbol.for("tsllvm.canvas.transitions");
const CANVAS_MODES = {
  fullscreen: ["fullscreenElement", "requestFullscreen", "exitFullscreen", "fullscreenchange", "fullscreenerror"],
  pointerLock: ["pointerLockElement", "requestPointerLock", "exitPointerLock", "pointerlockchange", "pointerlockerror"],
};

const ERRNO = { SUCCESS: 0, E2BIG: 1, EBADF: 8, EEXIST: 20, EINVAL: 28, EISDIR: 31, ENOENT: 44, ENOSYS: 52,
  ENOTDIR: 54, ENOTEMPTY: 55, ENOTSUP: 58, ENOTCAPABLE: 76 };

class ExitStatus {
  constructor(code) { this.code = code; }
}

export async function run(url, options = {}) {
  const host = new Host(url, options);
  await host.start();
  return host;
}

class Host {
  constructor(url, options) {
    this.url = url;
    this.options = options;
    this.args = options.args ?? argsFromQuery();
    this.env = options.env ?? { TZ: Intl.DateTimeFormat().resolvedOptions().timeZone };
    this.canvas = options.canvas ?? null;
    this.canvases = new Set();
    this.gfxOwner = null;
    this.outputElement = options.output ?? null;
    this.memory = null;
    this.exports = null;
    this.syncExports = null;
    this.decoders = [null, new TextDecoder(), new TextDecoder()];
    this.lines = ["", "", ""];
    this.transport = Promise.resolve();
    this.outputChunks = [];
    this.outputBytes = 0;
    this.outputFd = 1;
    this.outputScheduled = false;
    this.timer = null;
    this.pending = 0;
    this.depth = 0;
    this.finished = false;
    this.exitCode = null;
    this.gl = null;
    this.objects = [null];
    this.free = [];
    this.locations = [null];
    this.freeLocations = [];
    this.uniformsOf = new Map();
    this.deletedProgram = 0;
    this.audio = null;
    this.fetches = new Map();
    this.values = [null];
    this.spare = [];
    this.listeners = new Map();
    this.staged = [];
    this.armed = new Map();
    this.observers = new WeakMap();
    this.disposedObservers = new WeakSet();
    this.observerFinalizers = new FinalizationRegistry((id) => this.exports.tsllvm_dom_forget(id));
    // How many times the module has been entered, which is what tells a turn's
    // answer from a stale one: see `turn`.
    this.entries = 0;
    this.frames = new Map();
    this.nextPromise = 1;
    this.sockets = new Map();
    // JSPI: whether this browser can suspend the module, how many
    // activations are suspended, what wakes each, and the stacks a call
    // entered while one is suspended runs on. `onStack` is the rule.
    this.jspi = typeof WebAssembly.Suspending === "function" && typeof WebAssembly.promising === "function";
    this.suspended = 0;
    this.waiters = [];
    this.sp = null;
    this.stacks = [];
    this.live = 0;
    this.made = 0;
    this.stackless = 0;
    this.saidNoJspi = false;
    this.trace = null;
    this.nextIno = 1;
    this.root = this.mkdir();
    this.root.entries.set("tmp", this.mkdir());
    this.fds = new Map();
    this.nextFd = 4;
    this.extraPromising = [];
    this.hostFinishers = [];
  }

  // ----------------------------------------------------------------- start

  // A failure before the program has run has nowhere of its own to report:
  // the module is what posts to the terminal and there is no module yet. So
  // the page reports it the same way, which is what turns "the page has not
  // exited" into the line that says why.
  async start() {
    try {
      await this.load();
    } catch (e) {
      this.write(2, new TextEncoder().encode(`tsllvm: the page could not start the module: ${e}\n`));
      this.finish(1);
    }
  }

  async load() {
    // `?trace=wasi` on the page's URL writes every WASI call and its errno
    // to the program's standard error, which is what a file that will not
    // open is diagnosed from; `?trace=audio` writes the audio device's depth
    // there once a second.
    this.trace = new URLSearchParams(location.search).get("trace");
    const wasi = this.wasi();
    if (this.trace === "wasi") {
      for (const name of Object.keys(wasi)) {
        const f = wasi[name];
        wasi[name] = (...args) => {
          const r = f(...args);
          this.write(2, new TextEncoder().encode(`wasi ${name}(${args.join(", ")}) = ${r}\n`));
          return r;
        };
      }
    }
    const imports = {
      wasi_snapshot_preview1: proxied(wasi, (name) => () => {
        console.warn(`tsllvm: WASI ${name} is not something a page can do`);
        return ERRNO.ENOSYS;
      }),
      tsllvm: this.tsllvm(),
      gl: this.glImports(),
    };
    // Compiled first and instantiated after, so that the page can see what
    // the module asks for: the DOM's imports are a generated file of their
    // own and a program that reaches no `tsllvm:dom` never fetches it.
    const module = await WebAssembly.compileStreaming(fetch(this.url));
    if (WebAssembly.Module.imports(module).some((i) => i.module === "dom")) {
      imports.dom = this.checked(this.observing((await import("./tsllvm-dom.js")).imports(this)), ["js_drop"]);
    }
    // Load any declarative browser-host JS plugins declared by native packages
    // in `<stem>.hosts.json` (generated beside the `.wasm` by `tsllvm`).
    const hostsUrl = this.url.replace(/\.wasm(\?.*)?$/, ".hosts.json");
    if (hostsUrl !== this.url) {
      try {
        const res = await fetch(hostsUrl);
        if (res.ok) {
          const meta = await res.json();
          for (const plugin of meta?.plugins ?? []) {
            const mod = await import(plugin.file);
            if (typeof mod.register === "function") {
              const reg = await mod.register(this);
              if (reg?.tsllvm) Object.assign(imports.tsllvm, this.checked(reg.tsllvm));
              if (reg?.modules) {
                for (const [mname, mobj] of Object.entries(reg.modules)) {
                  imports[mname] = mobj;
                }
              }
              if (Array.isArray(reg?.promising)) this.extraPromising.push(...reg.promising);
              if (typeof reg?.onFinish === "function") this.hostFinishers.push(reg.onFinish);
            } else if (typeof mod.imports === "function") {
              const imp = await mod.imports(this);
              const mods = plugin.modules ?? [];
              if (mods.length === 1 && imp && typeof imp === "object" && !(mods[0] in imp)) {
                imports[mods[0]] = imp;
              } else {
                for (const mname of mods) {
                  if (imp && mname in imp) imports[mname] = imp[mname];
                }
              }
            }
          }
        }
      } catch {
        // Standalone .wasm served without a .hosts.json manifest: ignore.
      }
    }
    const instance = await WebAssembly.instantiate(module, imports);
    this.syncExports = instance.exports;
    this.sp = instance.exports.__stack_pointer ?? null;
    this.exports = this.promising(instance.exports);
    this.memory = instance.exports.memory;
    this.guard(() => {
      this.exports._initialize();
      return this.after(this.exports.__main_void(), (code) => {
        if (code !== 0) throw new ExitStatus(code);
        return this.turn();
      });
    });
  }

  // The entries that run the program's own code, wrapped so that a nested
  // pump inside one may suspend: `WebAssembly.promising` makes each answer a
  // promise, settled when the call has run to its end, suspended or not.
  // Everything else the page calls is a delivery that queues work for the
  // next turn and needs no wrapping. Without JSPI the exports are as they
  // are and `after` reads their answers directly.
  promising(exports) {
    if (!this.jspi) return exports;
    const out = Object.assign({}, exports);
    for (const name of ["__main_void", "tsllvm_turn", "tsllvm_dom_fire", "tsllvm_dom_frame", "tsllvm_dom_notify",
      "tsllvm_ws_open", "tsllvm_ws_message", "tsllvm_ws_error", "tsllvm_ws_close", ...this.extraPromising]) {
      if (typeof exports[name] !== "function") continue;
      const call = WebAssembly.promising(exports[name]);
      out[name] = (...args) => this.onStack(call, args);
    }
    return out;
  }

  // A call into the module, on a stack of its own where another activation
  // is suspended.
  //
  // wasi-libc keeps one shadow stack pointer in a global. An activation
  // suspends with it where its own frames end, so a call entered after
  // that starts below and overlaps nothing; what overlaps is the first one
  // resuming, which carries on below its own suspension point and writes
  // exactly where the second one's frames are. So a call entered while
  // anything is suspended gets a block the module allocated, the global is
  // switched to its top for the length of the call, and put back after,
  // suspended or not: a suspended activation's own pointer is restored by
  // `wait` when the page wakes it.
  //
  // Where the module exports no stack pointer, which is any build but this
  // target's, or where there is no block to be had, the call runs on the
  // one stack and `wait` refuses to suspend inside it rather than let two
  // activations share it.
  onStack(call, args) {
    if (!this.sp || this.live === 0) return this.counting(call, args);
    // Taken, never allocated: a block is allocated by `wait` on the way to
    // suspending, which is the one moment nothing else's frames are below
    // the stack pointer and `malloc`'s own frame can go there safely.
    const block = this.stacks.pop() ?? 0;
    if (block === 0) {
      this.stackless++;
      try {
        return this.counting(call, args);
      } finally {
        this.stackless--;
      }
    }
    const saved = this.sp.value;
    if (this.trace === "loop") this.say(`[loop] a stack of its own, ${this.live} live and ${this.suspended} suspended`);
    this.sp.value = block;
    const give = () => {
      this.sp.value = saved;
      this.stacks.push(block);
    };
    let answer;
    try {
      answer = this.counting(call, args);
    } catch (e) {
      give();
      throw e;
    }
    if (answer && typeof answer.then === "function") {
      // Suspended or not, the global goes back now: what the activation
      // itself needs is restored when it wakes, and what runs in the
      // meantime must not start inside this block.
      this.sp.value = saved;
      return answer.then((v) => {
        this.stacks.push(block);
        return v;
      }, (e) => {
        this.stacks.push(block);
        throw e;
      });
    }
    give();
    return answer;
  }

  // The call itself, counted: an activation that has not answered yet is one
  // whose frames are live, whether it is suspended now or woken and waiting
  // for its microtask, and what enters while one is live is what needs a
  // stack of its own.
  counting(call, args) {
    this.live++;
    let answer;
    try {
      answer = call(...args);
    } catch (e) {
      this.live--;
      throw e;
    }
    if (answer && typeof answer.then === "function") {
      return answer.then((v) => {
        this.live--;
        return v;
      }, (e) => {
        this.live--;
        throw e;
      });
    }
    this.live--;
    return answer;
  }

  // One spare block, from the module's own allocator, kept for whatever the
  // page enters next while this activation is suspended. Called on the way
  // into a suspension and nowhere else, for the reason above.
  spareStack() {
    if (this.stacks.length || this.made >= STACKS || !this.sp) return;
    if (typeof this.exports.tsllvm_stack_alloc !== "function") return;
    const base = this.exports.tsllvm_stack_alloc(STACK_BYTES);
    if (base === 0) return;
    this.made++;
    // The top, sixteen-byte aligned, since the stack grows down.
    this.stacks.push((base + STACK_BYTES) & ~15);
  }

  // Observations remain active across deliveries. Track targets separately:
  // unobserving one must not stop callbacks for the others, and a mutation
  // observer may wait for user input before there is anything to deliver.
  observing(table) {
    const out = {};
    for (const [key, f] of Object.entries(table)) {
      const arm = /^[A-Za-z]+Observer_observe/.test(key);
      const release = /^[A-Za-z]+Observer_(disconnect|unobserve)$/.test(key);
      if (!arm && !release) {
        out[key] = f;
        continue;
      }
      out[key] = (self, ...rest) => {
        if (arm && this.disposedObservers.has(this.value(self))) throw new Error("tsllvm: the observer has been disposed");
        const r = f(self, ...rest);
        const observer = this.value(self);
        if (arm) {
          let targets = this.armed.get(observer);
          if (!targets) this.armed.set(observer, targets = new Set());
          targets.add(this.value(rest[0]));
        } else if (key.endsWith("_unobserve")) {
          const targets = this.armed.get(observer);
          targets?.delete(this.value(rest[0]));
          if (targets?.size === 0) this.armed.delete(observer);
        } else this.armed.delete(observer);
        return r;
      };
    }
    return out;
  }

  // What an export answered, or a promise of it under JSPI, handed to `f`
  // either way.
  after(v, f) {
    return v && typeof v.then === "function" ? v.then(f) : f(v);
  }

  // One turn and the timer it asks for.
  //
  // Under JSPI a turn answers a promise, so its answer may arrive after the
  // page has delivered something else into the module: a `-1` meaning
  // "nothing left" was true when the turn ran and is not true now, and
  // acting on it ends the program in the middle of the work the delivery
  // queued. Every entry into the module counts, and a turn whose count has
  // moved on is left to the turn that delivery runs after itself.
  turn() {
    const at = this.entries;
    if (this.trace === "loop") this.say(`[loop] turn ${at} depth=${this.depth} pending=${this.pending} armed=${this.armed.size} live=${this.live}`);
    return this.after(this.exports.tsllvm_turn(), (ms) => {
      if (this.trace === "loop") this.say(`[loop] turn ${at} answered ${ms}, now at ${this.entries}`);
      if (at !== this.entries) return this.turn();
      this.schedule(ms);
    });
  }

  // A nested pump asking to be suspended until the page has delivered
  // something, or for `ms` at most where a timer is that far away. Refused,
  // with the reason written where the program's own output goes, where the
  // browser has no JSPI, where no separate shadow stack is available, where the pump is
  // inside a call the program made from a listener it dispatched itself (a
  // page's frame sits between the two and cannot be suspended across), and
  // where nothing the page holds could ever wake it, which is node's exit 13.
  wait(ms) {
    let why = null;
    if (!this.jspi) why = "this browser has no JavaScript Promise Integration, so a nested wait cannot be suspended";
    else if (this.stackless > 0) why = "more nested waits at once than the page has stacks for, and two cannot share one";
    else if (this.depth > 1) why = "a nested wait inside a listener the program dispatched itself";
    else if (this.pending === 0 && this.timer === null && ms < 0 && !this.interactive()) why = "nothing the page holds could settle it";
    if (why !== null) {
      if (!this.saidNoJspi) {
        this.saidNoJspi = true;
        this.write(2, new TextEncoder().encode(`tsllvm: the program waits inside a call for something only the page can deliver, and ${why}\n`));
      }
      return 0;
    }
    this.suspended++;
    this.spareStack();
    // Where this activation's own frames end. The global is the next
    // caller's to use while this one is suspended, so what wakes it puts
    // this back first.
    const sp = this.sp ? this.sp.value : 0;
    return new Promise((resolve) => {
      let done = false;
      const wake = () => {
        if (done) return;
        done = true;
        this.suspended--;
        const at = this.waiters.indexOf(wake);
        if (at !== -1) this.waiters.splice(at, 1);
        if (handle !== null) clearTimeout(handle);
        if (this.sp) this.sp.value = sp;
        resolve(1);
      };
      const handle = ms >= 0 ? setTimeout(wake, ms) : null;
      this.waiters.push(wake);
    });
  }

  // Something was delivered into the module: a suspended pump gets to look
  // again. A wake with nothing for it costs one check and one more wait.
  //
  // One at a time, since each resumption wants the stack pointer its own
  // suspension left and the write has to be the last one before the engine
  // takes over: the resumption is a microtask of the promise being
  // resolved, so the next wake is queued behind it.
  wake() {
    const ready = this.waiters.splice(0);
    const next = (i) => {
      if (i === ready.length) return;
      ready[i]();
      if (i + 1 < ready.length) queueMicrotask(() => next(i + 1));
    };
    next(0);
  }

  // Every entry into the module goes through this: an exit unwinds to
  // here as an `ExitStatus`, and anything else is the program dying the
  // way node reports it.
  guard(f) {
    if (this.finished) return;
    this.entries++;
    this.depth++;
    let r;
    try {
      r = f();
    } catch (e) {
      this.died(e);
    } finally {
      this.depth--;
    }
    // Under JSPI an entry that suspended answers a promise, and what it
    // throws later arrives as a rejection; the delivery itself has
    // happened, so a pump suspended elsewhere may look again.
    if (r && typeof r.then === "function") r.then(() => this.wake(), (e) => this.died(e));
    this.wake();
  }

  died(e) {
    if (e instanceof ExitStatus) {
      this.finish(e.code);
    } else {
      console.error(e);
      // Chrome's `stack` starts with the message and Firefox's does not, so
      // what goes to the program's standard error is the error itself and
      // then the frames, with the message never left out.
      const shown = String(e);
      const stack = e && e.stack ? String(e.stack) : "";
      const text = stack.startsWith(shown) ? stack : stack ? `${shown}\n${stack}` : shown;
      this.write(2, new TextEncoder().encode(text + "\n"));
      this.finish(1);
    }
  }

  // ------------------------------------------------------------------ loop

  interactive() {
    if (this.windowWakeQueued) return true;
    if (this.armed.size) return true;
    for (const listener of this.listeners.values()) if (!listener.owner) return true;
    for (const owner of this.canvases) if (owner.refed) return true;
    return false;
  }

  schedule(ms) {
    if (this.trace === "loop") this.say(`[loop] schedule ${ms} pending=${this.pending} armed=${this.armed.size}`);
    if (this.finished) return;
    if (this.timer !== null) {
      clearTimeout(this.timer);
      this.timer = null;
    }
    if (ms < 0) {
      // Event listeners and observations keep an interactive page callable
      // after its initial work has returned.
      if (this.pending === 0 && !this.interactive()) this.finish(0);
      return;
    }
    this.timer = setTimeout(() => this.tick(), ms);
  }

  tick() {
    this.timer = null;
    this.guard(() => this.turn());
  }

  finish(code) {
    if (this.finished) return;
    this.finished = true;
    this.exitCode = code;
    if (this.timer !== null) clearTimeout(this.timer);
    for (const owner of this.canvases) {
      try { this.closeCanvas(owner); }
      catch (error) { console.error(error); }
    }
    for (const [id, listener] of this.listeners) {
      // A pending browser grant still needs undoing after module exit.
      if (listener.transition) continue;
      this.unlisten(0, "", id);
      if (!listener.owner) this.exports.tsllvm_dom_forget(id);
    }
    for (const [id, frame] of this.frames) {
      this.cancelFrame(id);
      if (frame.dom) this.exports.tsllvm_dom_forget(id);
    }
    for (const obj of this.armed.keys()) {
      const idx = this.hold(obj);
      this.disposeObserver(idx);
      this.release(idx);
    }
    for (const id of this.fetches.keys()) this.fetchClose(id);
    for (const ws of this.sockets.values()) ws.close();
    this.sockets.clear();
    for (const fn of this.hostFinishers) {
      try { fn(); }
      catch (error) { console.error(error); }
    }
    this.audioClose();
    for (const fd of [1, 2]) {
      const tail = this.decoders[fd].decode();
      if (tail) this.show(fd, tail);
      if (this.lines[fd]) this.show(fd, "\n");
    }
    this.flushOutput();
    this.post(`/tsllvm/exit?code=${code}`, new Uint8Array(0));
    if (this.options.onExit) this.options.onExit(code);
  }

  // --------------------------------------------------------------- output

  write(fd, bytes) {
    if (bytes.length === 0) return;
    if (fd !== this.outputFd) this.flushOutput();
    this.outputFd = fd;
    this.outputChunks.push(bytes.slice());
    this.outputBytes += bytes.length;
    if (this.outputBytes >= 65536) this.flushOutput();
    if (!this.outputScheduled) {
      this.outputScheduled = true;
      queueMicrotask(() => {
        this.outputScheduled = false;
        this.flushOutput();
      });
    }
    const text = this.decoders[fd].decode(bytes, { stream: true });
    if (text) this.show(fd, text);
  }

  flushOutput() {
    if (this.outputBytes === 0) return;
    const bytes = new Uint8Array(this.outputBytes);
    let offset = 0;
    for (const chunk of this.outputChunks) {
      bytes.set(chunk, offset);
      offset += chunk.length;
    }
    this.outputChunks.length = 0;
    this.outputBytes = 0;
    this.post(`/tsllvm/out?fd=${this.outputFd}`, bytes);
  }

  // `?trace=loop`, which writes the loop's own turns and what each answered
  // where the program's standard error goes.
  say(text) { this.write(2, new TextEncoder().encode(text + "\n")); }

  show(fd, text) {
    this.lines[fd] += text;
    let i;
    while ((i = this.lines[fd].indexOf("\n")) >= 0) {
      const line = this.lines[fd].slice(0, i);
      this.lines[fd] = this.lines[fd].slice(i + 1);
      (fd === 2 ? console.error : console.log)(line);
      if (this.outputElement) this.outputElement.append(line + "\n");
    }
  }

  // In order, one after another, and only where a server is there to take
  // them: a page opened from a file has none, and the console has it all.
  // Not `keepalive`, whose bodies stop at 64 KB and drop the rest without a
  // word; the page stays open until the server has everything.
  post(path, body) {
    if (location.protocol !== "http:" && location.protocol !== "https:") return;
    this.transport = this.transport.then(() =>
      fetch(path, { method: "POST", body }).catch(() => {}));
  }

  // ----------------------------------------------------------------- WASI

  view() { return new DataView(this.memory.buffer); }
  bytes() { return new Uint8Array(this.memory.buffer); }
  cstr(ptr) {
    const b = this.bytes();
    let end = ptr;
    while (b[end] !== 0) end++;
    return new TextDecoder().decode(b.subarray(ptr, end));
  }
  text(ptr, len) { return new TextDecoder().decode(this.bytes().subarray(ptr, ptr + len)); }
  writeCstr(ptr, cap, text) {
    const enc = new TextEncoder().encode(text);
    const n = Math.min(enc.length, cap - 1);
    this.bytes().set(enc.subarray(0, n), ptr);
    this.bytes()[ptr + n] = 0;
    return n;
  }

  wasi() {
    const self = this;
    const encoder = new TextEncoder();
    const argv = [this.url.split("/").pop(), ...this.args].map((a) => encoder.encode(a + "\0"));
    const envv = Object.entries(this.env).map(([k, v]) => encoder.encode(`${k}=${v}\0`));
    const sizes = (list, countPtr, sizePtr) => {
      const v = self.view();
      v.setUint32(countPtr, list.length, true);
      v.setUint32(sizePtr, list.reduce((n, a) => n + a.length, 0), true);
      return ERRNO.SUCCESS;
    };
    const fill = (list, ptrs, buf) => {
      const v = self.view();
      const b = self.bytes();
      let at = buf;
      list.forEach((a, i) => {
        v.setUint32(ptrs + 4 * i, at, true);
        b.set(a, at);
        at += a.length;
      });
      return ERRNO.SUCCESS;
    };
    return {
      args_sizes_get: (c, s) => sizes(argv, c, s),
      args_get: (p, b) => fill(argv, p, b),
      environ_sizes_get: (c, s) => sizes(envv, c, s),
      environ_get: (p, b) => fill(envv, p, b),
      clock_res_get: (id, out) => {
        self.view().setBigUint64(out, 1000n, true);
        return ERRNO.SUCCESS;
      },
      clock_time_get: (id, precision, out) => {
        const ns = id === 0
          ? BigInt(Math.round(Date.now())) * 1000000n
          : BigInt(Math.round(performance.now() * 1e6));
        self.view().setBigUint64(out, ns, true);
        return ERRNO.SUCCESS;
      },
      random_get: (ptr, len) => {
        const b = self.bytes();
        for (let at = 0; at < len; at += 65536) {
          crypto.getRandomValues(b.subarray(ptr + at, ptr + Math.min(len, at + 65536)));
        }
        return ERRNO.SUCCESS;
      },
      fd_write: (fd, iovs, count, written) => {
        const v = self.view();
        const all = self.gather(iovs, count);
        if (fd === 1 || fd === 2) {
          self.write(fd, all);
        } else {
          const f = self.fds.get(fd);
          if (!f || f.node.kind !== "file") return ERRNO.EBADF;
          f.node.write(f.append ? f.node.size : f.pos, all);
          f.pos = (f.append ? f.node.size : f.pos + all.length);
        }
        v.setUint32(written, all.length, true);
        return ERRNO.SUCCESS;
      },
      fd_read: (fd, iovs, count, read) => {
        const v = self.view();
        if (fd === 0) {
          v.setUint32(read, 0, true);
          return ERRNO.SUCCESS;
        }
        const f = self.fds.get(fd);
        if (!f || f.node.kind !== "file") return ERRNO.EBADF;
        let total = 0;
        for (let i = 0; i < count; i++) {
          const ptr = v.getUint32(iovs + 8 * i, true);
          const len = v.getUint32(iovs + 8 * i + 4, true);
          const n = Math.max(0, Math.min(len, f.node.size - f.pos));
          if (n === 0) break;
          self.bytes().set(f.node.data.subarray(f.pos, f.pos + n), ptr);
          f.pos += n;
          total += n;
        }
        v.setUint32(read, total, true);
        return ERRNO.SUCCESS;
      },
      fd_pread: (fd, iovs, count, offset, read) => {
        const f = self.fds.get(fd);
        if (!f || f.node.kind !== "file") return ERRNO.EBADF;
        const v = self.view();
        let at = Number(offset);
        let total = 0;
        for (let i = 0; i < count; i++) {
          const ptr = v.getUint32(iovs + 8 * i, true);
          const len = v.getUint32(iovs + 8 * i + 4, true);
          const n = Math.max(0, Math.min(len, f.node.size - at));
          if (n === 0) break;
          self.bytes().set(f.node.data.subarray(at, at + n), ptr);
          at += n;
          total += n;
        }
        v.setUint32(read, total, true);
        return ERRNO.SUCCESS;
      },
      fd_pwrite: (fd, iovs, count, offset, written) => {
        const f = self.fds.get(fd);
        if (!f || f.node.kind !== "file") return ERRNO.EBADF;
        const all = self.gather(iovs, count);
        f.node.write(Number(offset), all);
        self.view().setUint32(written, all.length, true);
        return ERRNO.SUCCESS;
      },
      fd_close: (fd) => {
        if (fd <= 2) return ERRNO.SUCCESS;
        return self.fds.delete(fd) ? ERRNO.SUCCESS : ERRNO.EBADF;
      },
      fd_fdstat_get: (fd, out) => {
        const v = self.view();
        let type = 2; // character device
        if (fd === 3) {
          type = 3; // the root, a directory
        } else if (fd > 3) {
          const f = self.fds.get(fd);
          if (!f) return ERRNO.EBADF;
          type = f.node.kind === "dir" ? 3 : 4;
        }
        v.setUint8(out, type);
        v.setUint16(out + 2, 0, true);
        v.setBigUint64(out + 8, ~0n & 0xffffffffffffffffn, true);
        v.setBigUint64(out + 16, ~0n & 0xffffffffffffffffn, true);
        return ERRNO.SUCCESS;
      },
      fd_fdstat_set_flags: () => ERRNO.SUCCESS,
      // The one preopen is the root, as descriptor 3, which wasi-libc reads
      // as "/" and also answers "." from once the working directory is it.
      fd_prestat_get: (fd, out) => {
        if (fd !== 3) return ERRNO.EBADF;
        const v = self.view();
        v.setUint8(out, 0);
        v.setUint32(out + 4, 1, true);
        return ERRNO.SUCCESS;
      },
      fd_prestat_dir_name: (fd, ptr, len) => {
        if (fd !== 3) return ERRNO.EBADF;
        if (len >= 1) self.bytes()[ptr] = 47;
        return ERRNO.SUCCESS;
      },
      fd_seek: (fd, offset, whence, out) => {
        const f = self.fds.get(fd);
        if (!f || f.node.kind !== "file") return ERRNO.EBADF;
        const base = whence === 0 ? 0 : whence === 1 ? f.pos : f.node.size;
        const pos = base + Number(offset);
        if (pos < 0) return ERRNO.EINVAL;
        f.pos = pos;
        self.view().setBigUint64(out, BigInt(pos), true);
        return ERRNO.SUCCESS;
      },
      fd_tell: (fd, out) => {
        const f = self.fds.get(fd);
        if (!f) return ERRNO.EBADF;
        self.view().setBigUint64(out, BigInt(f.pos), true);
        return ERRNO.SUCCESS;
      },
      fd_filestat_get: (fd, out) => {
        const f = fd === 3 ? { node: self.root } : self.fds.get(fd);
        if (!f) return ERRNO.EBADF;
        self.filestat(f.node, out);
        return ERRNO.SUCCESS;
      },
      fd_filestat_set_size: (fd, size) => {
        const f = self.fds.get(fd);
        if (!f || f.node.kind !== "file") return ERRNO.EBADF;
        f.node.truncate(Number(size));
        return ERRNO.SUCCESS;
      },
      fd_filestat_set_times: () => ERRNO.SUCCESS,
      fd_readdir: (fd, buf, len, cookie, used) => {
        const f = self.fds.get(fd);
        if (!f || f.node.kind !== "dir") return ERRNO.EBADF;
        const names = [".", "..", ...f.node.entries.keys()];
        const enc = new TextEncoder();
        let at = 0;
        const v = self.view();
        for (let i = Number(cookie); i < names.length; i++) {
          const name = enc.encode(names[i]);
          const node = names[i] === "." || names[i] === ".." ? f.node : f.node.entries.get(names[i]);
          const need = 24 + name.length;
          if (at + need > len) {
            at = len;
            break;
          }
          v.setBigUint64(buf + at, BigInt(i + 1), true);
          v.setBigUint64(buf + at + 8, BigInt(node.ino), true);
          v.setUint32(buf + at + 16, name.length, true);
          v.setUint8(buf + at + 20, node.kind === "dir" ? 3 : 4);
          self.bytes().set(name, buf + at + 24);
          at += need;
        }
        v.setUint32(used, at, true);
        return ERRNO.SUCCESS;
      },
      fd_sync: () => ERRNO.SUCCESS,
      fd_datasync: () => ERRNO.SUCCESS,
      path_open: (dirfd, dirflags, ptr, len, oflags, rightsBase, rightsInh, fdflags, out) => {
        const base = self.dirOf(dirfd);
        if (!base) return ERRNO.EBADF;
        const path = self.pathAt(ptr, len);
        const parent = self.lookup(base, path, true);
        if (!parent) return ERRNO.ENOENT;
        const name = path.split("/").filter((p) => p.length && p !== ".").pop();
        let node = name === undefined ? parent : parent.entries.get(name);
        const create = (oflags & 1) !== 0;
        const dir = (oflags & 2) !== 0;
        const excl = (oflags & 4) !== 0;
        const trunc = (oflags & 8) !== 0;
        if (!node) {
          if (!create) return ERRNO.ENOENT;
          node = dir ? self.mkdir() : self.mkfile();
          parent.entries.set(name, node);
        } else if (create && excl) {
          return ERRNO.EEXIST;
        }
        if (dir && node.kind !== "dir") return ERRNO.ENOTDIR;
        if (trunc && node.kind === "file") node.truncate(0);
        const fd = self.nextFd++;
        self.fds.set(fd, { node, pos: 0, append: (fdflags & 1) !== 0 });
        self.view().setUint32(out, fd, true);
        return ERRNO.SUCCESS;
      },
      path_filestat_get: (dirfd, flags, ptr, len, out) => {
        const base = self.dirOf(dirfd);
        if (!base) return ERRNO.EBADF;
        const node = self.lookup(base, self.pathAt(ptr, len), false);
        if (!node) return ERRNO.ENOENT;
        self.filestat(node, out);
        return ERRNO.SUCCESS;
      },
      path_filestat_set_times: () => ERRNO.SUCCESS,
      path_create_directory: (dirfd, ptr, len) => {
        const base = self.dirOf(dirfd);
        if (!base) return ERRNO.EBADF;
        const path = self.pathAt(ptr, len);
        const parent = self.lookup(base, path, true);
        if (!parent) return ERRNO.ENOENT;
        const name = path.split("/").filter((p) => p.length && p !== ".").pop();
        if (parent.entries.has(name)) return ERRNO.EEXIST;
        parent.entries.set(name, self.mkdir());
        return ERRNO.SUCCESS;
      },
      path_unlink_file: (dirfd, ptr, len) => self.remove(dirfd, ptr, len, "file"),
      path_remove_directory: (dirfd, ptr, len) => self.remove(dirfd, ptr, len, "dir"),
      path_rename: (dirfd, ptr, len, dirfd2, ptr2, len2) => {
        const from = self.dirOf(dirfd);
        const to = self.dirOf(dirfd2);
        if (!from || !to) return ERRNO.EBADF;
        const a = self.pathAt(ptr, len);
        const b = self.pathAt(ptr2, len2);
        const pa = self.lookup(from, a, true);
        const pb = self.lookup(to, b, true);
        if (!pa || !pb) return ERRNO.ENOENT;
        const na = a.split("/").filter((p) => p.length && p !== ".").pop();
        const nb = b.split("/").filter((p) => p.length && p !== ".").pop();
        const node = pa.entries.get(na);
        if (!node) return ERRNO.ENOENT;
        pa.entries.delete(na);
        pb.entries.set(nb, node);
        return ERRNO.SUCCESS;
      },
      path_readlink: () => ERRNO.EINVAL,
      path_symlink: () => ERRNO.ENOTSUP,
      path_link: () => ERRNO.ENOTSUP,
      // A poll with nothing to wait for: a zero timeout, or a file that
      // is always ready, is answered; a wait for time or for a byte that
      // has not arrived is what a page cannot do, and reaching one is a
      // fault in the runtime rather than in the program, and is said so.
      poll_oneoff: (subs, events, count, out) => {
        const v = self.view();
        let n = 0;
        let waits = false;
        for (let i = 0; i < count; i++) {
          const at = subs + 48 * i;
          const userdata = v.getBigUint64(at, true);
          const type = v.getUint8(at + 8);
          let ready = false;
          if (type === 0) {
            const timeout = v.getBigUint64(at + 24, true);
            const absolute = (v.getUint16(at + 40, true) & 1) !== 0;
            const now = BigInt(Math.round(performance.now() * 1e6));
            ready = absolute ? timeout <= now : timeout === 0n;
          } else {
            const fd = v.getUint32(at + 16, true);
            ready = fd <= 2 || self.fds.has(fd);
          }
          if (!ready) {
            waits = true;
            continue;
          }
          const e = events + 32 * n++;
          v.setBigUint64(e, userdata, true);
          v.setUint16(e + 8, 0, true);
          v.setUint8(e + 10, type);
          v.setBigUint64(e + 16, 0n, true);
          v.setUint16(e + 24, 0, true);
        }
        if (n === 0 && waits) throw new Error("tsllvm: the loop tried to wait under a browser");
        v.setUint32(out, n, true);
        return ERRNO.SUCCESS;
      },
      proc_exit: (code) => {
        throw new ExitStatus(code);
      },
      sched_yield: () => ERRNO.SUCCESS,
    };
  }

  // ------------------------------------------------------------ the files

  // A file system in memory, rooted at "/", which is also the working
  // directory: a program writes an asset and reads it back, and a page
  // that fetched one puts it here for raylib to load. Nothing survives the
  // page.
  mkfile() { return { kind: "file", ino: this.nextIno++, data: new Uint8Array(0), size: 0,
    write(at, bytes) {
      const end = at + bytes.length;
      if (end > this.data.length) {
        const grown = new Uint8Array(Math.max(end, this.data.length * 2, 64));
        grown.set(this.data.subarray(0, this.size));
        this.data = grown;
      }
      this.data.set(bytes, at);
      if (end > this.size) this.size = end;
    },
    truncate(n) { if (n < this.size) this.data.fill(0, n, this.size); this.size = n; } }; }
  mkdir() { return { kind: "dir", ino: this.nextIno++, entries: new Map() }; }
  dirOf(fd) {
    if (fd === 3) return this.root;
    const f = this.fds.get(fd);
    return f && f.node.kind === "dir" ? f.node : null;
  }
  pathAt(ptr, len) { return new TextDecoder().decode(this.bytes().subarray(ptr, ptr + len)); }
  lookup(base, path, parent) {
    const parts = path.split("/").filter((p) => p.length && p !== ".");
    if (parent) parts.pop();
    let node = path.startsWith("/") ? this.root : base;
    for (const p of parts) {
      if (node.kind !== "dir") return null;
      node = p === ".." ? node : node.entries.get(p);
      if (!node) return null;
    }
    return node;
  }
  remove(dirfd, ptr, len, kind) {
    const base = this.dirOf(dirfd);
    if (!base) return ERRNO.EBADF;
    const path = this.pathAt(ptr, len);
    const parent = this.lookup(base, path, true);
    const name = path.split("/").filter((p) => p.length && p !== ".").pop();
    const node = parent && parent.entries.get(name);
    if (!node) return ERRNO.ENOENT;
    if (node.kind !== kind) return kind === "dir" ? ERRNO.ENOTDIR : ERRNO.EISDIR;
    if (kind === "dir" && node.entries.size) return ERRNO.ENOTEMPTY;
    parent.entries.delete(name);
    return ERRNO.SUCCESS;
  }
  filestat(node, out) {
    const v = this.view();
    v.setBigUint64(out, 0n, true);
    v.setBigUint64(out + 8, BigInt(node.ino), true);
    v.setUint8(out + 16, node.kind === "dir" ? 3 : 4);
    v.setBigUint64(out + 24, 1n, true);
    v.setBigUint64(out + 32, BigInt(node.kind === "file" ? node.size : 0), true);
    const now = BigInt(Date.now()) * 1000000n;
    v.setBigUint64(out + 40, now, true);
    v.setBigUint64(out + 48, now, true);
    v.setBigUint64(out + 56, now, true);
  }
  gather(iovs, count) {
    const v = this.view();
    let total = 0;
    const parts = [];
    for (let i = 0; i < count; i++) {
      const ptr = v.getUint32(iovs + 8 * i, true);
      const len = v.getUint32(iovs + 8 * i + 4, true);
      parts.push(this.bytes().subarray(ptr, ptr + len));
      total += len;
    }
    const all = new Uint8Array(total);
    let at = 0;
    for (const p of parts) {
      all.set(p, at);
      at += p.length;
    }
    return all;
  }

  // --------------------------------------------------------------- tsllvm

  tsllvm() {
    const self = this;
    return {
      ...this.checked(this.windowImports()),
      ...this.checked(this.gpuImports()),
      wait: self.jspi ? new WebAssembly.Suspending((ms) => self.wait(ms)) : (ms) => self.wait(ms),
      canvas_init: (width, height, scale) => self.canvasInit(width, height, scale) ? 1 : 0,
      canvas_size: (wp, hp) => {
        const v = self.view();
        v.setInt32(wp, self.canvas ? self.canvas.width : 0, true);
        v.setInt32(hp, self.canvas ? self.canvas.height : 0, true);
      },
      canvas_resize: (width, height, scale) => self.canvasResize(width, height, scale),
      canvas_close: () => self.canvasClose(),
      screen_size: (wp, hp) => {
        const v = self.view();
        v.setInt32(wp, screen.width, true);
        v.setInt32(hp, screen.height, true);
      },
      device_pixel_ratio: () => window.devicePixelRatio || 1,
      set_title: (ptr) => { document.title = self.cstr(ptr); },
      fullscreen: (on) => {
        if (self.gfxOwner) self.canvasMode(self.gfxOwner, "fullscreen", on !== 0).catch(() => {});
      },
      cursor_show: (shown) => {
        if (self.canvas) self.canvas.style.cursor = shown ? self.cursorName : "none";
      },
      cursor_lock: (locked) => {
        if (self.gfxOwner) self.canvasMode(self.gfxOwner, "pointerLock", locked !== 0).catch(() => {});
      },
      cursor_kind: (kind) => {
        self.cursorName = CURSORS[kind] ?? "default";
        if (self.canvas && self.canvas.style.cursor !== "none") self.canvas.style.cursor = self.cursorName;
      },
      open_url: (ptr) => { window.open(self.cstr(ptr), "_blank"); },
      clipboard_set: (ptr) => { navigator.clipboard?.writeText(self.cstr(ptr)).catch(() => {}); },
      clipboard_get: (buf, cap) => self.writeCstr(buf, cap, self.clipboard ?? ""),
      base_url: (buf, cap) => self.writeCstr(buf, cap, location.href),
      gamepads: (state, pads) => self.gamepads(state, pads),
      gamepad_name: (pad, buf, cap) => self.writeCstr(buf, cap, self.gamepad(pad)?.id ?? ""),
      gamepad_vibrate: (pad, left, right, ms) => {
        const actuator = self.gamepad(pad)?.vibrationActuator;
        actuator?.playEffect?.("dual-rumble", { startDelay: 0, duration: ms, weakMagnitude: left, strongMagnitude: right })?.catch?.(() => {});
      },
      fetch_begin: (id, url, url_len, method, method_len, follow) =>
        self.fetchBegin(id, self.text(url, url_len), self.text(method, method_len), follow),
      fetch_header: (id, name, name_len, value, value_len) =>
        self.fetchOf(id)?.headers.append(self.text(name, name_len), self.text(value, value_len)),
      fetch_body: (id, bytes, len) => {
        const f = self.fetchOf(id);
        if (f) f.body = self.bytes().slice(bytes, bytes + len);
      },
      fetch_send: (id) => self.fetchSend(id),
      fetch_pull: (id, on) => self.fetchPull(id, on !== 0),
      fetch_abort: (id) => self.fetchAbort(id),
      fetch_close: (id) => self.fetchClose(id),
      ws_open: (id, url, url_len, protocols, protocols_len) =>
        self.wsOpen(id, self.text(url, url_len), protocols_len < 0 ? null : self.text(protocols, protocols_len)),
      ws_send: (id, ptr, len, binary) => self.wsSend(id, ptr, len, binary !== 0),
      ws_close: (id, code, reason, reason_len) =>
        self.wsClose(id, code, reason_len < 0 ? null : self.text(reason, reason_len)),
      ws_buffered: (id) => self.sockets.get(id)?.bufferedAmount ?? 0,
      audio_open: (channels, rate, chunk) => self.audioOpen(channels, rate, chunk),
      audio_start: () => self.audioRun(true),
      audio_stop: () => self.audioRun(false),
      audio_close: () => self.audioClose(),
    };
  }

  gpuImports() {
    const object = handle => {
      const value = this.value(handle);
      if (!value) throw new TypeError("the WebGPU object is unavailable");
      return value;
    };
    const texts = (ptr, count) => {
      const view = this.view(), base = ptr >>> 0;
      return Array.from({ length: count }, (_, i) =>
        this.text(view.getUint32(base + i * 8, true), view.getInt32(base + i * 8 + 4, true)));
    };
    const numbers = (ptr, count) => {
      const view = this.view(), base = ptr >>> 0;
      return Array.from({ length: count }, (_, i) => view.getFloat64(base + i * 8, true));
    };
    const imageCopy = (texture, aspect, mipLevel, x, y, z) => ({
      texture: object(texture), aspect, mipLevel, origin: { x, y, z },
    });
    const bufferLayout = (offset, bytesPerRow, hasBytesPerRow, rowsPerImage, hasRowsPerImage) => ({
      offset, bytesPerRow: hasBytesPerRow ? bytesPerRow : undefined,
      rowsPerImage: hasRowsPerImage ? rowsPerImage : undefined,
    });
    const pipelinePromise = pending => {
      const result = Promise.prototype.then.call(Promise.resolve(pending),
        pipeline => ({ pipeline, errorMessage: "", errorReason: "" }),
        error => {
          if (typeof GPUPipelineError === "undefined" || !(error instanceof GPUPipelineError)) throw error;
          return { pipeline: null, errorMessage: error.message, errorReason: error.reason };
        });
      return this.promise(result, "obj");
    };
    const canvasLease = (handle, open = true) => {
      const lease = object(handle);
      if (lease.host !== this || lease.released || lease.owner?.host !== this)
        throw new TypeError("the GPU canvas context is unavailable");
      if (open && (lease.owner.closed || this.finished))
        throw new DOMException("the GPU canvas window is closed", "InvalidStateError");
      return lease;
    };
    return {
      gpu_canvas: handle => this.gpuCanvasAcquire(object(handle)),
      gpu_canvas_configure: (handle, descriptor) => {
        const lease = canvasLease(handle);
        lease.context.configure(object(descriptor));
        lease.lastTexture = null;
        lease.generation++;
        if (lease.owner.closed || lease.released || this.finished) {
          try { this.gpuCanvasUnconfigure(lease); }
          catch (error) { console.error(error); }
          throw new DOMException("the GPU canvas window closed during configuration", "InvalidStateError");
        }
      },
      gpu_canvas_unconfigure: handle => this.gpuCanvasUnconfigure(canvasLease(handle, false)),
      gpu_canvas_generation: handle => {
        const lease = canvasLease(handle);
        this.gpuCanvasTexture(lease);
        return lease.generation;
      },
      gpu_canvas_texture: handle => this.hold(this.gpuCanvasTexture(canvasLease(handle))),
      gpu_canvas_drop: handle => this.gpuCanvasDrop(object(handle)),
      gpu_descriptor_new: array => this.hold(array ? [] : Object.create(null)),
      gpu_descriptor_number: (handle, key, keyLength, value) => { object(handle)[this.text(key, keyLength)] = value; },
      gpu_descriptor_boolean: (handle, key, keyLength, value) => { object(handle)[this.text(key, keyLength)] = value !== 0; },
      gpu_descriptor_text: (handle, key, keyLength, value, valueLength) => {
        object(handle)[this.text(key, keyLength)] = this.text(value, valueLength);
      },
      gpu_descriptor_object: (handle, key, keyLength, child) => {
        object(handle)[this.text(key, keyLength)] = child === 0 ? null : object(child);
      },
      gpu_descriptor_push: (handle, child) => object(handle).push(child === 0 ? null : object(child)),
      gpu_descriptor_push_text: (handle, value, length) => object(handle).push(this.text(value, length)),
      gpu_instance: () => {
        if (typeof navigator === "undefined" || !navigator.gpu)
          throw new DOMException("WebGPU is unavailable", "NotSupportedError");
        return this.hold(navigator.gpu);
      },
      gpu_request_adapter: (handle, power, powerLength, fallback, level, levelLength) => {
        const options = { forceFallbackAdapter: fallback !== 0, featureLevel: this.text(level, levelLength) };
        if (powerLength) options.powerPreference = this.text(power, powerLength);
        return this.promise(object(handle).requestAdapter(options), "obj");
      },
      gpu_adapter_text: (handle, field) => {
        const name = ["vendor", "architecture", "device", "description"][field];
        if (name === undefined) throw new RangeError("invalid GPU adapter information field");
        return this.give(object(handle).info[name]);
      },
      gpu_adapter_fallback: handle => Number(object(handle).info.isFallbackAdapter),
      gpu_feature_names: (handle, wgsl) => this.giveStrings(Array.from(wgsl
        ? object(handle).wgslLanguageFeatures : object(handle).features)),
      gpu_limit: (handle, name, length) => {
        const value = object(handle).limits[this.text(name, length)];
        if (typeof value !== "number") throw new TypeError("unknown WebGPU limit");
        return value;
      },
      gpu_adapter_number: (handle, field) => {
        const name = ["subgroupMinSize", "subgroupMaxSize"][field];
        if (name === undefined) throw new RangeError("invalid GPU adapter numeric field");
        const value = object(handle).info[name];
        if (typeof value !== "number")
          throw new DOMException("GPU adapter numeric information is unavailable", "NotSupportedError");
        return value;
      },
      gpu_preferred_format: handle => this.give(object(handle).getPreferredCanvasFormat()),
      gpu_features: (strings, count) => {
        const view = this.view(), base = strings >>> 0;
        const features = Array.from({ length: count }, (_, i) =>
          this.text(view.getUint32(base + i * 8, true), view.getInt32(base + i * 8 + 4, true)));
        return this.hold(features);
      },
      gpu_limits: (strings, values, count) => {
        const view = this.view(), base = strings >>> 0, numbers = values >>> 0;
        const limits = Object.create(null);
        for (let i = 0; i < count; i++) {
          const name = this.text(view.getUint32(base + i * 8, true), view.getInt32(base + i * 8 + 4, true));
          limits[name] = view.getFloat64(numbers + i * 8, true);
        }
        return this.hold(limits);
      },
      gpu_request_device: (handle, label, length, features, limits, queueLabel, queueLength) =>
        this.promise(object(handle).requestDevice({ label: this.text(label, length),
          requiredFeatures: object(features), requiredLimits: object(limits),
          defaultQueue: { label: this.text(queueLabel, queueLength) },
        }), "obj"),
      gpu_queue: handle => this.hold(object(handle).queue),
      gpu_set_label: (handle, label, length) => { object(handle).label = this.text(label, length); },
      gpu_destroy: handle => object(handle).destroy(),
      gpu_create_buffer: (handle, label, length, size, usage, mapped) => this.hold(object(handle).createBuffer({
        label: this.text(label, length), size, usage, mappedAtCreation: mapped !== 0,
      })),
      gpu_create_texture: (device, text, numeric, formats) => {
        const [label, dimension, format, textureBindingViewDimension] = texts(text, 4);
        const [width, height, depthOrArrayLayers, mipLevelCount, sampleCount, usage] = numbers(numeric, 6);
        return this.hold(object(device).createTexture({ label, size: { width, height, depthOrArrayLayers },
          mipLevelCount, sampleCount, dimension, format, usage, viewFormats: object(formats),
          textureBindingViewDimension: textureBindingViewDimension || undefined,
        }));
      },
      gpu_texture_view: (texture, text, numeric) => {
        const [label, format, dimension, aspect, swizzle] = texts(text, 5);
        const [baseMipLevel, mipLevelCount, hasMipLevelCount, baseArrayLayer, arrayLayerCount, hasArrayLayerCount, usage] = numbers(numeric, 7);
        return this.hold(object(texture).createView({ label, format: format || undefined,
          dimension: dimension || undefined, aspect, swizzle, baseMipLevel, baseArrayLayer, usage,
          mipLevelCount: hasMipLevelCount ? mipLevelCount : undefined,
          arrayLayerCount: hasArrayLayerCount ? arrayLayerCount : undefined,
        }));
      },
      gpu_create_sampler: (device, text, numeric) => {
        const [label, addressModeU, addressModeV, addressModeW, magFilter, minFilter, mipmapFilter, compare] = texts(text, 8);
        const [lodMinClamp, lodMaxClamp, maxAnisotropy] = numbers(numeric, 3);
        return this.hold(object(device).createSampler({ label, addressModeU, addressModeV, addressModeW,
          magFilter, minFilter, mipmapFilter, compare: compare || undefined, lodMinClamp, lodMaxClamp, maxAnisotropy,
        }));
      },
      gpu_texture_number: (texture, field) => {
        const name = ["width", "height", "depthOrArrayLayers", "mipLevelCount", "sampleCount", "usage"][field];
        if (name === undefined) throw new RangeError("invalid GPU texture information field");
        return object(texture)[name];
      },
      gpu_texture_text: (texture, field) => {
        const name = ["dimension", "format", "textureBindingViewDimension"][field];
        if (name === undefined) throw new RangeError("invalid GPU texture information field");
        const value = object(texture)[name];
        return this.give(field === 2 && value === undefined ? "" : value);
      },
      gpu_copy_buffer_texture: (encoder, buffer, texture, aspect, aspectLength, numeric, toTexture) => {
        const [offset, bytesPerRow, hasBytesPerRow, rowsPerImage, hasRowsPerImage,
          mipLevel, x, y, z, width, height, depthOrArrayLayers] = numbers(numeric, 12);
        const image = imageCopy(texture, this.text(aspect, aspectLength), mipLevel, x, y, z);
        const data = { buffer: object(buffer), ...bufferLayout(offset, bytesPerRow, hasBytesPerRow, rowsPerImage, hasRowsPerImage) };
        const size = { width, height, depthOrArrayLayers };
        if (toTexture) object(encoder).copyBufferToTexture(data, image, size);
        else object(encoder).copyTextureToBuffer(image, data, size);
      },
      gpu_copy_texture: (encoder, source, destination, text, numeric) => {
        const [sourceAspect, destinationAspect] = texts(text, 2);
        const [sourceMip, sourceX, sourceY, sourceZ, destinationMip, destinationX, destinationY, destinationZ,
          width, height, depthOrArrayLayers] = numbers(numeric, 11);
        object(encoder).copyTextureToTexture(imageCopy(source, sourceAspect, sourceMip, sourceX, sourceY, sourceZ),
          imageCopy(destination, destinationAspect, destinationMip, destinationX, destinationY, destinationZ),
          { width, height, depthOrArrayLayers });
      },
      gpu_write_texture: (queue, texture, aspect, aspectLength, numeric, data, length) => {
        const [offset, bytesPerRow, hasBytesPerRow, rowsPerImage, hasRowsPerImage,
          mipLevel, x, y, z, width, height, depthOrArrayLayers] = numbers(numeric, 12);
        object(queue).writeTexture(imageCopy(texture, this.text(aspect, aspectLength), mipLevel, x, y, z),
          new Uint8Array(this.memory.buffer, data >>> 0, length),
          bufferLayout(offset, bytesPerRow, hasBytesPerRow, rowsPerImage, hasRowsPerImage),
          { width, height, depthOrArrayLayers });
      },
      gpu_buffer_info: (handle, field) => {
        const buffer = object(handle);
        if (field === 0) return buffer.size;
        if (field === 1) return buffer.usage;
        if (field === 2) {
          const state = ["unmapped", "pending", "mapped"].indexOf(buffer.mapState);
          if (state < 0) throw new TypeError("invalid GPU buffer map state");
          return state;
        }
        throw new RangeError("invalid GPU buffer information field");
      },
      gpu_map_async: (handle, mode, offset, size, given) =>
        this.promise(object(handle).mapAsync(mode, offset, given ? size : undefined), "void"),
      gpu_mapped_range: (handle, offset, size, given) =>
        this.hold(object(handle).getMappedRange(offset, given ? size : undefined)),
      gpu_range_size: handle => object(handle).byteLength,
      gpu_range_copy: (handle, data, size, toHost) => {
        const range = new Uint8Array(object(handle));
        if (range.byteLength !== size) throw new RangeError("GPU mapped range size changed");
        const bytes = new Uint8Array(this.memory.buffer, data >>> 0, size);
        if (toHost) range.set(bytes);
        else bytes.set(range);
      },
      gpu_unmap: handle => object(handle).unmap(),
      gpu_write_buffer: (queue, buffer, offset, data, size) =>
        object(queue).writeBuffer(object(buffer), offset, new Uint8Array(this.memory.buffer, data >>> 0, size)),
      gpu_create_encoder: (handle, label, length) =>
        this.hold(object(handle).createCommandEncoder({ label: this.text(label, length) })),
      gpu_copy_buffer: (encoder, source, sourceOffset, destination, destinationOffset, size) =>
        object(encoder).copyBufferToBuffer(object(source), sourceOffset, object(destination), destinationOffset, size),
      gpu_finish: (handle, label, length) => this.hold(object(handle).finish({ label: this.text(label, length) })),
      gpu_submit: (handle, commands, count) => {
        const view = this.view();
        const values = Array.from({ length: count }, (_, i) => object(view.getInt32((commands >>> 0) + i * 4, true)));
        object(handle).submit(values);
      },
      gpu_work_done: handle => this.promise(object(handle).onSubmittedWorkDone(), "void"),
      gpu_create_render_pipeline: (device, descriptor) => this.hold(object(device).createRenderPipeline(object(descriptor))),
      gpu_render_pipeline_async: (device, descriptor) =>
        pipelinePromise(object(device).createRenderPipelineAsync(object(descriptor))),
      gpu_compute_pipeline_async: (device, descriptor) =>
        pipelinePromise(object(device).createComputePipelineAsync(object(descriptor))),
      gpu_pipeline_result: (handle, pipelinePointer) => {
        const result = object(handle);
        const length = this.giveStrings([result.errorMessage, result.errorReason]);
        const pipeline = this.hold(result.pipeline);
        try { this.view().setInt32(pipelinePointer >>> 0, pipeline, true); }
        catch (error) { if (pipeline) this.release(pipeline); throw error; }
        return length;
      },
      gpu_shader_info: shader => this.promise(object(shader).getCompilationInfo(), "obj"),
      gpu_shader_message_count: info => object(info).messages.length,
      gpu_shader_message: (info, index, numeric) => {
        const item = object(info).messages[index];
        if (!item) throw new RangeError("invalid GPU compilation message index");
        const values = [item.length, item.lineNum, item.linePos, item.offset];
        const length = this.giveStrings([item.message, item.type]);
        const view = this.view(), base = numeric >>> 0;
        values.forEach((value, i) => view.setFloat64(base + i * 8, value, true));
        return length;
      },
      gpu_begin_render_pass: (encoder, descriptor) => this.hold(object(encoder).beginRenderPass(object(descriptor))),
      gpu_create_bundle_encoder: (device, descriptor) => this.hold(object(device).createRenderBundleEncoder(object(descriptor))),
      gpu_finish_bundle: (encoder, label, length) => this.hold(object(encoder).finish({ label: this.text(label, length) })),
      gpu_render_set_pipeline: (encoder, pipeline) => object(encoder).setPipeline(object(pipeline)),
      gpu_render_set_group: (encoder, index, group, offsets, count, start, length) =>
        object(encoder).setBindGroup(index, group === 0 ? null : object(group),
          new Uint32Array(this.memory.buffer, offsets >>> 0, count), start, length),
      gpu_render_vertex: (encoder, slot, buffer, offset, size, given) =>
        object(encoder).setVertexBuffer(slot, buffer === 0 ? null : object(buffer), offset, given ? size : undefined),
      gpu_render_index: (encoder, buffer, format, length, offset, size, given) =>
        object(encoder).setIndexBuffer(object(buffer), this.text(format, length), offset, given ? size : undefined),
      gpu_draw: (encoder, count, instances, first, firstInstance) => object(encoder).draw(count, instances, first, firstInstance),
      gpu_draw_indexed: (encoder, count, instances, first, baseVertex, firstInstance) =>
        object(encoder).drawIndexed(count, instances, first, baseVertex, firstInstance),
      gpu_draw_indirect: (encoder, buffer, offset, indexed) => {
        if (indexed) object(encoder).drawIndexedIndirect(object(buffer), offset);
        else object(encoder).drawIndirect(object(buffer), offset);
      },
      gpu_viewport: (pass, x, y, width, height, minDepth, maxDepth) => object(pass).setViewport(x, y, width, height, minDepth, maxDepth),
      gpu_scissor: (pass, x, y, width, height) => object(pass).setScissorRect(x, y, width, height),
      gpu_blend: (pass, r, g, b, a) => object(pass).setBlendConstant({ r, g, b, a }),
      gpu_stencil: (pass, reference) => object(pass).setStencilReference(reference),
      gpu_occlusion_begin: (pass, index) => object(pass).beginOcclusionQuery(index),
      gpu_occlusion_end: pass => object(pass).endOcclusionQuery(),
      gpu_execute_bundles: (pass, bundles, count) => {
        const view = this.view(), base = bundles >>> 0;
        object(pass).executeBundles(Array.from({ length: count }, (_, i) => object(view.getInt32(base + i * 4, true))));
      },
      gpu_render_end: pass => object(pass).end(),
      gpu_debug: (encoder, op, text, length) => {
        const value = object(encoder);
        if (op === 0) value.pushDebugGroup(this.text(text, length));
        else if (op === 1) value.popDebugGroup();
        else if (op === 2) value.insertDebugMarker(this.text(text, length));
        else throw new RangeError("invalid GPU debug operation");
      },
      gpu_clear_buffer: (encoder, buffer, offset, size, given) =>
        object(encoder).clearBuffer(object(buffer), offset, given ? size : undefined),
      gpu_create_query: (device, label, labelLength, type, typeLength, count) =>
        this.hold(object(device).createQuerySet({ label: this.text(label, labelLength), type: this.text(type, typeLength), count })),
      gpu_query_type: query => this.give(object(query).type),
      gpu_query_count: query => object(query).count,
      gpu_resolve_queries: (encoder, query, first, count, buffer, offset) =>
        object(encoder).resolveQuerySet(object(query), first, count, object(buffer), offset),
      gpu_create_pipeline_layout: (device, label, labelLength, layouts, count, immediateSize) => {
        const view = this.view(), base = layouts >>> 0;
        const bindGroupLayouts = Array.from({ length: count }, (_, i) => {
          const handle = view.getInt32(base + i * 4, true);
          return handle === 0 ? null : object(handle);
        });
        return this.hold(object(device).createPipelineLayout({ label: this.text(label, labelLength), bindGroupLayouts, immediateSize }));
      },
      gpu_create_shader: (device, label, labelLength, code, codeLength) =>
        this.hold(object(device).createShaderModule({
          label: this.text(label, labelLength), code: this.text(code, codeLength),
        })),
      gpu_create_compute_pipeline: (device, label, labelLength, shader, entry, entryLength, entryGiven, constants, layout) => {
        const compute = { module: object(shader), constants: object(constants) };
        if (entryGiven) compute.entryPoint = this.text(entry, entryLength);
        return this.hold(object(device).createComputePipeline({
          label: this.text(label, labelLength), layout: layout === 0 ? "auto" : object(layout), compute,
        }));
      },
      gpu_bind_group_layout: (pipeline, index) => this.hold(object(pipeline).getBindGroupLayout(index)),
      gpu_import_external_texture: (device, source, label, labelLength, colorSpace, colorSpaceLength) =>
        this.hold(object(device).importExternalTexture({ source: object(source),
          label: this.text(label, labelLength), colorSpace: this.text(colorSpace, colorSpaceLength) })),
      gpu_copy_external_image: (queue, source, destination, size) =>
        object(queue).copyExternalImageToTexture(object(source), object(destination), object(size)),
      gpu_set_immediates: (encoder, offset, data, size) =>
        object(encoder).setImmediates(offset, this.bytes().subarray(data >>> 0, (data >>> 0) + size)),
      gpu_on_uncaptured: (device, on) => {
        const target = object(device);
        const existing = this.gpuErrorListeners?.get(device);
        if (existing) { target.removeEventListener("uncapturederror", existing); this.gpuErrorListeners.delete(device); }
        if (!on) return;
        const listener = event => {
          const error = event.error;
          const kind = error instanceof GPUValidationError ? 1
            : error instanceof GPUOutOfMemoryError ? 2 : 3;
          this.onStack(this.exports.tsllvm_gpu_uncaptured, [device, kind, this.give(error.message)]);
        };
        this.gpuErrorListeners ??= new Map();
        this.gpuErrorListeners.set(device, listener);
        target.addEventListener("uncapturederror", listener);
      },
      gpu_device_lost: device => this.promise(object(device).lost, "obj"),
      gpu_device_lost_info: info => this.giveStrings([object(info).reason, object(info).message]),
      gpu_create_bind_group_layout: (device, descriptor) =>
        this.hold(object(device).createBindGroupLayout(object(descriptor))),
      gpu_create_bind_group: (device, label, labelLength, layout, buffers, bindings, count) => {
        const view = this.view(), base = buffers >>> 0, metadata = bindings >>> 0;
        const entries = Array.from({ length: count }, (_, i) => {
          const at = metadata + i * 40;
          const held = object(view.getInt32(base + i * 4, true));
          const kind = view.getFloat64(at + 8, true);
          if (kind !== 0) return { binding: view.getFloat64(at, true), resource: held };
          const resource = { buffer: held, offset: view.getFloat64(at + 16, true) };
          if (view.getFloat64(at + 32, true)) resource.size = view.getFloat64(at + 24, true);
          return { binding: view.getFloat64(at, true), resource };
        });
        return this.hold(object(device).createBindGroup({
          label: this.text(label, labelLength), layout: object(layout), entries,
        }));
      },
      gpu_begin_compute_pass: (encoder, label, labelLength, timestamps) =>
        this.hold(object(encoder).beginComputePass({ label: this.text(label, labelLength),
          timestampWrites: timestamps === 0 ? undefined : object(timestamps) })),
      gpu_compute_pipeline: (pass, pipeline) => object(pass).setPipeline(object(pipeline)),
      gpu_compute_group: (pass, index, group, offsets, count, start, length) =>
        object(pass).setBindGroup(index, group === 0 ? null : object(group),
          new Uint32Array(this.memory.buffer, offsets >>> 0, count), start, length),
      gpu_dispatch: (pass, x, y, z) => object(pass).dispatchWorkgroups(x, y, z),
      gpu_dispatch_indirect: (pass, buffer, offset) => object(pass).dispatchWorkgroupsIndirect(object(buffer), offset),
      gpu_compute_end: pass => object(pass).end(),
      gpu_push_error_scope: (handle, filter, length) => object(handle).pushErrorScope(this.text(filter, length)),
      gpu_pop_error_scope: handle => this.promise(object(handle).popErrorScope(), "obj"),
      gpu_error_info: (handle, kind) => {
        const error = object(handle);
        let tag;
        if (typeof GPUValidationError !== "undefined" && error instanceof GPUValidationError) tag = 1;
        else if (typeof GPUOutOfMemoryError !== "undefined" && error instanceof GPUOutOfMemoryError) tag = 2;
        else if (typeof GPUInternalError !== "undefined" && error instanceof GPUInternalError) tag = 3;
        else throw new TypeError("unrecognized WebGPU error scope result");
        const length = this.give(error.message);
        this.view().setFloat64(kind >>> 0, tag, true);
        return length;
      },
    };
  }

  // --------------------------------------------------------------- window

  gpuCanvasAcquire(owner) {
    if (owner.host !== this || owner.closed || this.finished)
      throw new DOMException("the GPU canvas window is closed or foreign", "InvalidStateError");
    if (owner.gpuCanvasLease)
      throw new DOMException("the window already has a GPU canvas context", "InvalidStateError");
    const lease = { host: this, owner, context: null, lastTexture: null, generation: 0, released: false };
    owner.leases++;
    owner.gpuCanvasLease = lease;
    try {
      lease.context = this.canvasContext(owner, "webgpu");
      if (!lease.context) throw new DOMException("the canvas has an incompatible context", "InvalidStateError");
      if (owner.closed || this.finished)
        throw new DOMException("the window closed while acquiring its GPU context", "InvalidStateError");
      return this.hold(lease);
    } catch (error) {
      try { this.gpuCanvasDrop(lease); }
      catch (cleanupError) { console.error(cleanupError); }
      if (owner.closed) owner.context = null;
      throw error;
    }
  }

  gpuCanvasTexture(lease) {
    const texture = lease.context.getCurrentTexture();
    if (lease.owner.closed || lease.released || this.finished)
      throw new DOMException("the GPU canvas window is closed", "InvalidStateError");
    if (lease.lastTexture !== texture) {
      lease.lastTexture = texture;
      lease.generation++;
    }
    return texture;
  }

  gpuCanvasUnconfigure(lease) {
    try { lease.context?.unconfigure(); }
    finally {
      lease.lastTexture = null;
      lease.generation++;
    }
  }

  gpuCanvasDrop(lease) {
    if (lease.host !== this || lease.owner?.host !== this)
      throw new TypeError("the GPU canvas context belongs to another host");
    if (lease.released) return;
    lease.released = true;
    try { this.gpuCanvasUnconfigure(lease); }
    finally {
      if (lease.owner.gpuCanvasLease === lease) delete lease.owner.gpuCanvasLease;
      lease.owner.leases--;
      this.releaseCanvas(lease.owner);
    }
  }

  windowImports() {
    const owner = handle => {
      const value = this.value(handle);
      if (!value || value.host !== this || value.closed) throw new Error("the window is closed");
      return value;
    };
    return {
      request_frame: (id, handle) => this.scheduleFrame(`runtime:${id}`, t =>
        this.after(this.exports.tsllvm_frame(id, t - performance.now()), () => this.turn()),
        handle === 0 ? null : owner(handle)),
      cancel_frame: id => this.cancelFrame(`runtime:${id}`),
      window_open: (id, width, height, title, length, options) =>
        this.windowOpen(id, width, height, this.text(title, length), options),
      window_close: handle => this.closeCanvas(owner(handle)),
      window_ref: (handle, refed) => { owner(handle).refed = refed !== 0; },
      window_backend: handle => { owner(handle); return this.give("browser"); },
      window_capabilities: handle => {
        const w = owner(handle);
        const features = [0, 0, 0, 0, 0, 1,
          document.fullscreenEnabled && typeof w.canvas.requestFullscreen === "function" ? 2 : 0,
          typeof w.canvas.requestPointerLock === "function" ? 2 : 0,
          typeof navigator.clipboard?.readText === "function" ? 2 : 0,
          typeof navigator.clipboard?.writeText === "function" ? 2 : 0, 1];
        return features.reduce((mask, value, index) => mask | (value << (index * 2)), 0);
      },
      window_cursor: (handle, ptr, length) => {
        const w = owner(handle), cursor = this.text(ptr, length);
        if (!["default", "text", "wait", "crosshair", "progress", "nwse-resize", "nesw-resize",
          "ew-resize", "ns-resize", "move", "not-allowed", "pointer", "nw-resize", "n-resize",
          "ne-resize", "e-resize", "se-resize", "s-resize", "sw-resize", "w-resize", "none"].includes(cursor))
          throw new RangeError("unsupported window cursor");
        w.canvas.style.cursor = cursor;
      },
      window_monitor: (handle, numbers) => {
        owner(handle);
        if (typeof screen === "undefined" || !screen)
          throw new DOMException("screen information is unavailable", "NotSupportedError");
        const { left, top, width, height, availLeft, availTop, availWidth, availHeight } = screen;
        if (!Number.isFinite(width) || !Number.isFinite(height))
          throw new DOMException("screen dimensions are unavailable", "NotSupportedError");
        const positionKnown = Number.isFinite(left) && Number.isFinite(top);
        const workAreaKnown = [availLeft, availTop, availWidth, availHeight].every(Number.isFinite);
        const values = [0, positionKnown ? left : 0, positionKnown ? top : 0, width, height,
          workAreaKnown ? availLeft : 0, workAreaKnown ? availTop : 0,
          workAreaKnown ? availWidth : 0, workAreaKnown ? availHeight : 0,
          window.devicePixelRatio, 0, 1, Number(positionKnown), Number(workAreaKnown)];
        const length = this.give("");
        const view = this.view();
        values.forEach((value, index) => view.setFloat64(numbers + index * 8, value, true));
        return length;
      },
      window_read: (handle, numbers, ids) => this.windowRead(owner(handle), numbers, ids),
      window_dimension: (handle, which) => {
        const w = owner(handle), rect = w.canvas.getBoundingClientRect();
        return [w.width, w.height, w.canvas.width, w.canvas.height, w.scale, rect.left, rect.top][which];
      },
      window_flags: handle => {
        const w = owner(handle);
        const focused = (w.canvas.getRootNode?.() ?? document).activeElement;
        return (w.canvas.hidden ? 0 : 1) | (focused === w.canvas || (w.textInput && focused === w.textInput) ? 2 : 0)
          | (this.ownsCanvasMode(w, "fullscreenElement") ? 16 : 0)
          | (this.ownsCanvasMode(w, "pointerLockElement") ? 32 : 0);
      },
      window_title: handle => this.give(owner(handle).title),
      window_set_title: (handle, title, length) => {
        const w = owner(handle);
        w.title = this.text(title, length);
        w.canvas.setAttribute("aria-label", w.title);
      },
      window_action: (handle, op, a, b) => this.windowAction(owner(handle), op, a, b),
      window_mode: (handle, op, enabled) => this.promise(
        this.canvasMode(owner(handle), op === 0 ? "fullscreen" : "pointerLock", enabled !== 0), "void"),
      window_text_input: (handle, enabled, x, y, width, height, cursor) =>
        this.windowText(owner(handle), enabled !== 0, x, y, width, height, cursor),
      window_clipboard: (handle, ptr, length) => {
        owner(handle);
        let result;
        try {
          if (!navigator.clipboard) throw new DOMException("clipboard access is unavailable", "NotSupportedError");
          result = length < 0 ? navigator.clipboard.readText() : navigator.clipboard.writeText(this.text(ptr, length));
        } catch (error) { result = Promise.reject(error); }
        return this.promise(result, length < 0 ? "str" : "void");
      },
    };
  }

  windowOpen(id, width, height, title, options) {
    if (typeof document === "undefined" || typeof window === "undefined")
      throw new DOMException("windows require a document", "NotSupportedError");
    if (options & 16) throw new DOMException("always-on-top windows are unavailable in a page", "NotSupportedError");
    const w = this.openCanvas(width, height, options & 4 ? window.devicePixelRatio || 1 : 1);
    w.id = id;
    w.title = title;
    w.highDpi = (options & 4) !== 0;
    w.focusable = !(options & 32);
    w.events = [];
    w.eventIndex = 0;
    w.pointers = new Map();
    w.windowHandle = this.hold(w);
    try {
      w.canvas.hidden = !(options & 2);
      w.canvas.tabIndex = options & 32 ? -1 : 0;
      w.canvas.setAttribute("aria-label", title);
      w.canvas.style.resize = options & 1 ? "both" : "none";
      w.canvas.style.overflow = "auto";
      w.canvas.style.touchAction = "none";
      this.windowInput(w);
      w.resizeObserver = new ResizeObserver(entries => {
        if (w.closed) return;
        for (const entry of entries) {
          if (entry.target !== w.canvas) continue;
          const { width, height } = entry.contentRect;
          const box = entry.devicePixelContentBoxSize?.[0];
          const vertical = /^(vertical|sideways)/.test(getComputedStyle(w.canvas).writingMode);
          const pixels = box && w.highDpi ? (vertical ? [box.blockSize, box.inlineSize] : [box.inlineSize, box.blockSize]) : null;
          if (width > 0 && height > 0) this.windowSize(w, width, height, pixels);
        }
      });
      try { w.resizeObserver.observe(w.canvas, { box: "device-pixel-content-box" }); }
      catch { w.resizeObserver.observe(w.canvas); }
      this.listenOwned(w, window, "resize", () => this.windowSize(w, w.width, w.height));
      this.windowDpi(w);
      if (!w.canvas.hidden && w.focusable) w.canvas.focus();
      if (w.closed) throw new Error("the window closed while opening");
      return w.windowHandle;
    } catch (error) {
      this.closeCanvas(w);
      throw error;
    }
  }

  windowEvent(w, type, fields = {}) {
    if (w.closed || this.finished) return;
    w.events.push({ type, timeStamp: performance.now(), ...fields });
    if (this.windowWakeQueued) return;
    this.windowWakeQueued = true;
    queueMicrotask(() => {
      this.windowWakeQueued = false;
      this.guard(() => {
        this.onStack(this.exports.tsllvm_window_ready, []);
        return this.turn();
      });
    });
  }

  windowRead(w, numbers, ids) {
    if (w.eventIndex === w.events.length) return -1;
    const event = w.events[w.eventIndex++];
    if (w.eventIndex === w.events.length) { w.events = []; w.eventIndex = 0; }
    else if (w.eventIndex > 1024 && w.eventIndex * 2 > w.events.length) {
      w.events = w.events.slice(w.eventIndex);
      w.eventIndex = 0;
    }
    const length = this.giveStrings([event.code ?? "", event.deltaUnit ?? "", event.key ?? "",
      event.text ?? "", event.type, ...(event.candidates ?? [])]);
    const values = [event.button ?? -1, event.buttons ?? 0, event.candidateHorizontal ? 1 : 0,
      event.candidateIndex ?? -1, event.deltaX ?? 0, event.deltaY ?? 0, event.height ?? 0,
      event.length ?? -1, event.modifiers ?? 0, event.pressure ?? 0, event.repeat ? 1 : 0,
      event.start ?? -1, event.timeStamp - performance.now(), event.width ?? 0, w.id, event.x ?? 0, event.y ?? 0];
    const view = this.view();
    values.forEach((value, i) => view.setFloat64((numbers >>> 0) + i * 8, value, true));
    view.setBigInt64(ids >>> 0, BigInt(event.deviceId ?? 0), true);
    view.setBigInt64((ids >>> 0) + 8, BigInt(event.pointerId ?? 0), true);
    return length;
  }

  windowDpi(w) {
    if (typeof window.matchMedia !== "function") return;
    const media = window.matchMedia(`(resolution: ${window.devicePixelRatio || 1}dppx)`);
    const id = this.listenOwned(w, media, "change", () => {
      this.unlisten(0, "", id);
      this.windowSize(w, w.width, w.height);
      if (!w.closed) this.windowDpi(w);
    });
  }

  windowSize(w, width, height, measuredPixels = null) {
    const scale = w.highDpi ? window.devicePixelRatio || 1 : 1;
    const resized = width !== w.width || height !== w.height;
    const scaled = scale !== w.scale;
    if (!resized && !scaled && !measuredPixels) return;
    const pixels = measuredPixels ?? [Math.round(width * scale), Math.round(height * scale)];
    const backing = w.canvas.width !== pixels[0] || w.canvas.height !== pixels[1];
    if (!resized && !scaled && !backing) return;
    w.width = width; w.height = height; w.scale = scale;
    if (w.canvas.width !== pixels[0]) w.canvas.width = pixels[0];
    if (w.canvas.height !== pixels[1]) w.canvas.height = pixels[1];
    if (resized) this.windowEvent(w, "resized", { width, height });
    if (scaled) this.windowEvent(w, "scaleChanged", { width: scale });
    if (backing) this.windowEvent(w, "pixelSizeChanged", { width: pixels[0], height: pixels[1] });
  }

  windowAction(w, op, a, b) {
    switch (op) {
      case 0:
        w.canvas.style.width = `${a}px`; w.canvas.style.height = `${b}px`;
        this.windowSize(w, a, b);
        return;
      case 1:
        if (w.canvas.hidden !== !a) {
          if (!a) this.windowText(w, false, 0, 0, 0, 0, 0);
          if (w.closed) return;
          w.canvas.hidden = !a;
          this.windowEvent(w, a ? "shown" : "hidden");
        }
        return;
      case 2:
        if (!w.focusable) throw new DOMException("the window is not focusable", "InvalidStateError");
        (w.textEnabled && w.textInput ? w.textInput : w.canvas).focus(); return;
      case 10: w.canvas.style.opacity = String(a); return;
      case 13: w.canvas.style.minWidth = a > 0 ? `${a}px` : ""; w.canvas.style.minHeight = b > 0 ? `${b}px` : ""; return;
      case 14: w.canvas.style.maxWidth = a > 0 ? `${a}px` : ""; w.canvas.style.maxHeight = b > 0 ? `${b}px` : ""; return;
      default: throw new DOMException("this window control is not available in a page", "NotSupportedError");
    }
  }

  windowInput(w) {
    const c = w.canvas;
    const on = (node, type, fn, options) => this.listenOwned(w, node, type, fn, options);
    const mods = e => (e.shiftKey ? 1 : 0) | (e.ctrlKey ? 2 : 0) | (e.altKey ? 4 : 0)
      | (e.metaKey ? 8 : 0) | (e.getModifierState?.("CapsLock") ? 16 : 0) | (e.getModifierState?.("NumLock") ? 32 : 0);
    w.listenKeys = node => {
      on(node, "keydown", e => this.windowEvent(w, "keyDown", {
        code: e.code, key: e.key, modifiers: mods(e), repeat: e.repeat, timeStamp: e.timeStamp }));
      on(node, "keyup", e => this.windowEvent(w, "keyUp", {
        code: e.code, key: e.key, modifiers: mods(e), timeStamp: e.timeStamp }));
      for (const type of ["focus", "blur"]) on(node, type, e => {
        if (e.relatedTarget === c || (w.textInput && e.relatedTarget === w.textInput)) return;
        this.windowEvent(w, type, { timeStamp: e.timeStamp });
      });
    };
    w.listenKeys(c);
    const at = (e, motion = false) => {
      const rect = c.getBoundingClientRect();
      const sx = rect.width ? w.width / rect.width : 0, sy = rect.height ? w.height / rect.height : 0;
      return { x: (e.clientX - rect.left) * sx, y: (e.clientY - rect.top) * sy,
        ...(motion ? { deltaX: (e.movementX ?? 0) * sx, deltaY: (e.movementY ?? 0) * sy } : {}) };
    };
    for (const [dom, suffix] of [["pointerdown", "Down"], ["pointerup", "Up"],
      ["pointermove", "Move"], ["pointercancel", "Cancel"], ["pointerenter", "Enter"], ["pointerleave", "Leave"]]) {
      const pointer = e => {
        if (dom === "pointerdown") {
          if (w.focusable) (w.textEnabled && w.textInput ? w.textInput : c).focus();
          if (w.closed) return;
          if (e.isTrusted) c.setPointerCapture(e.pointerId);
        }
        const type = e.pointerType === "touch" ? "touch" : e.pointerType === "pen" ? "pen" : "pointer";
        const fields = { ...at(e, true), pointerId: e.pointerId, button: e.button,
          buttons: e.buttons, pressure: e.pressure, modifiers: mods(e), deltaUnit: "pixel",
          timeStamp: e.timeStamp };
        if (dom === "pointerdown" || dom === "pointermove" || dom === "pointerup") {
          const before = w.pointers.get(e.pointerId)?.buttons ?? 0;
          if (type === "pointer") {
            const changed = before ^ e.buttons;
            for (const [mask, button] of [[1, 0], [2, 2], [4, 1], [8, 3], [16, 4]]) {
              if (changed & mask) this.windowEvent(w, "pointer" + (e.buttons & mask ? "Down" : "Up"), { ...fields, button });
            }
            if (dom === "pointermove") this.windowEvent(w, "pointerMove", fields);
          } else this.windowEvent(w, type + suffix, fields);
          if (e.buttons || dom === "pointerdown") w.pointers.set(e.pointerId, { buttons: e.buttons, type });
          else w.pointers.delete(e.pointerId);
        } else this.windowEvent(w, type + suffix, fields);
        if (dom === "pointerup" || dom === "pointercancel") w.pointers.delete(e.pointerId);
      };
      on(c, dom, pointer);
      if (dom === "pointerup" || dom === "pointercancel" || dom === "pointermove") on(window, dom, e => {
        if (w.pointers.has(e.pointerId) && !e.composedPath().includes(c)) pointer(e);
      });
    }
    on(c, "lostpointercapture", e => {
      if (w.pointers.has(e.pointerId)) this.windowEvent(w, "pointerCaptureLost", { ...at(e), pointerId: e.pointerId });
    });
    on(c, "wheel", e => {
      this.windowEvent(w, "wheel", { ...at(e), deltaX: e.deltaX, deltaY: e.deltaY,
        deltaUnit: ["pixel", "line", "page"][e.deltaMode], modifiers: mods(e), timeStamp: e.timeStamp });
      e.preventDefault();
    }, { passive: false });
    on(document, "fullscreenchange", () => {
      const active = this.ownsCanvasMode(w, "fullscreenElement");
      if (active !== !!w.fullscreen) {
        w.fullscreen = active;
        this.windowEvent(w, active ? "enterFullscreen" : "leaveFullscreen");
      }
    });
    on(document, "pointerlockchange", () => {
      const active = this.ownsCanvasMode(w, "pointerLockElement");
      if (active !== !!w.pointerLocked) {
        w.pointerLocked = active;
        this.windowEvent(w, active ? "pointerLocked" : "pointerUnlocked");
      }
    });
    const beginDrop = () => {
      if (!w.dragging) { w.dragging = true; this.windowEvent(w, "dropBegin"); }
    };
    on(c, "dragenter", e => { e.preventDefault(); beginDrop(); });
    on(c, "dragover", e => {
      e.preventDefault(); beginDrop();
      this.windowEvent(w, "dropPosition", { ...at(e), timeStamp: e.timeStamp });
    });
    on(c, "dragleave", e => {
      if (w.dragging) {
        w.dragging = false;
        this.windowEvent(w, "dropComplete", { ...at(e), timeStamp: e.timeStamp });
      }
    });
    on(c, "drop", e => {
      e.preventDefault(); beginDrop();
      w.dragging = false;
      const point = at(e);
      const text = e.dataTransfer?.getData("text/plain") || e.dataTransfer?.getData("text/uri-list") || "";
      if (text) this.windowEvent(w, "dropText", { ...point, text, timeStamp: e.timeStamp });
      const files = Array.from(e.dataTransfer?.files ?? []);
      const serial = w.dropSerial = (w.dropSerial ?? 0) + 1;
      Promise.all(files.map(async (file, index) => {
        let name = file.name.replace(/[\\/]/g, "_") || "unnamed";
        if (name === "." || name === "..") name = "_" + name;
        return { path: `/drop/${w.id}/${serial}/${index}/${name}`, bytes: new Uint8Array(await file.arrayBuffer()) };
      })).then(values => {
        if (w.closed || this.finished) return;
        for (const value of values) {
          this.putFile(value.path, value.bytes);
          this.windowEvent(w, "dropFile", { ...point, text: value.path });
        }
        this.windowEvent(w, "dropComplete", point);
      }, error => {
        if (w.closed || this.finished) return;
        this.windowEvent(w, "dropError", { ...point, key: error?.name ?? "Error", text: String(error?.message ?? error) });
        this.windowEvent(w, "dropComplete", point);
      });
    });
  }

  windowText(w, enabled, x, y, width, height, cursor) {
    const generation = w.textGeneration = (w.textGeneration ?? 0) + 1;
    if (enabled && (!w.focusable || w.canvas.hidden || !w.canvas.isConnected))
      throw new DOMException("text input needs an attached visible focusable window", "InvalidStateError");
    w.textEnabled = enabled;
    if (!enabled) {
      if (w.caretFrame !== undefined) { this.cancelFrame(w.caretFrame); w.caretFrame = undefined; }
      const input = w.textInput;
      if (!input) return;
      const root = input.getRootNode();
      if (root.activeElement === input && w.focusable && !w.canvas.hidden) w.canvas.focus();
      else input.blur();
      if (w.closed || w.textGeneration !== generation) return;
      input.hidden = true;
      input.value = "";
      if (w.composing) this.windowEvent(w, "composition", { text: "" });
      w.composing = false;
      return;
    }
    if (!w.textInput) {
      let input;
      try {
        input = document.createElement("textarea");
        input.setAttribute("aria-label", "Text input");
        input.autocomplete = "off";
        input.spellcheck = false;
        Object.assign(input.style, { position: "fixed", opacity: "0", pointerEvents: "none", padding: "0",
          margin: "0", border: "0", fontSize: "16px", resize: "none" });
        w.listenKeys(input);
        const on = (type, fn) => this.listenOwned(w, input, type, e => { if (w.textEnabled) fn(e); });
        const commit = e => {
          const text = input.value;
          input.value = "";
          if (text) this.windowEvent(w, "textInput", { text, timeStamp: e.timeStamp });
        };
        on("compositionstart", e => {
          w.composing = true;
          this.windowEvent(w, "composition", { text: e.data, timeStamp: e.timeStamp });
        });
        on("compositionupdate", e => this.windowEvent(w, "composition", { text: e.data, timeStamp: e.timeStamp }));
        on("compositionend", e => {
          w.composing = false;
          this.windowEvent(w, "composition", { text: "", timeStamp: e.timeStamp });
          commit(e);
        });
        on("input", e => { if (!w.composing && !e.isComposing) commit(e); });
        w.canvas.parentNode.insertBefore(input, w.canvas.nextSibling);
        if (w.closed) throw new Error("the window closed while starting text input");
        w.textInput = input;
      } catch (error) {
        for (const [id, listener] of this.listeners) {
          if (listener.owner === w && listener.node === input) this.unlisten(0, "", id);
        }
        input?.remove();
        w.textEnabled = false;
        throw error;
      }
    }
    w.caret = { x, y, width, height, cursor };
    const input = w.textInput;
    this.windowCaret(w);
    this.windowCaretFrame(w);
    input.hidden = false;
    input.focus();
  }

  windowCaret(w) {
    if (!w.textEnabled || !w.textInput || w.closed) return;
    const { x, y, width, height, cursor } = w.caret;
    const rect = w.canvas.getBoundingClientRect();
    const sx = rect.width / w.width, sy = rect.height / w.height;
    const values = { left: `${rect.left + (x + cursor) * sx}px`, top: `${rect.top + y * sy}px`,
      width: `${Math.max(1, width * sx)}px`, height: `${Math.max(1, height * sy)}px` };
    for (const [name, value] of Object.entries(values)) {
      if (w.textInput.style[name] !== value) w.textInput.style[name] = value;
    }
  }

  windowCaretFrame(w) {
    if (w.caretFrame !== undefined || !w.textEnabled || w.closed) return;
    const id = Symbol("caret");
    this.scheduleFrame(id, () => {
      w.caretFrame = undefined;
      this.windowCaret(w);
      this.windowCaretFrame(w);
    }, w);
    w.caretFrame = id;
  }

  openCanvas(width, height, scale, canvas = undefined, onClose = undefined) {
    if (this.finished) throw new Error("tsllvm: the page has finished");
    if (canvas === undefined) {
      canvas = this.options.canvas ?? document.getElementById("tsllvm");
      if (canvas?.[CANVAS_OWNER]) {
        if (this.options.canvas === canvas && canvas[CANVAS_OWNER].host !== this)
          throw new Error("tsllvm: canvas belongs to another host");
        canvas = null;
      }
    }
    if (canvas?.[CANVAS_OWNER]) throw new Error("tsllvm: canvas already has an owner");
    const created = !canvas;
    canvas ??= document.createElement("canvas");
    const owner = { host: this, canvas, created, closed: false, refed: true,
      width, height, scale: scale || 1, contextKind: null, context: null,
      leases: 0, transitions: new Map(), modeWanted: new Map(), onClose };
    canvas[CANVAS_OWNER] = owner;
    this.canvases.add(owner);
    try {
      this.sizeCanvas(owner, width, height, scale);
      if (created) document.body.append(canvas);
      return owner;
    } catch (error) {
      this.closeCanvas(owner);
      throw error;
    }
  }

  sizeCanvas(owner, width, height, scale = owner.scale) {
    if (owner.closed || owner.host !== this) throw new Error("tsllvm: canvas is closed or foreign");
    owner.width = width;
    owner.height = height;
    owner.scale = scale || 1;
    owner.canvas.width = Math.round(width * owner.scale);
    owner.canvas.height = Math.round(height * owner.scale);
    owner.canvas.style.width = `${width}px`;
    owner.canvas.style.height = `${height}px`;
  }

  canvasContext(owner, kind, options) {
    if (owner.closed || owner.host !== this) throw new Error("tsllvm: canvas is closed or foreign");
    if (owner.contextKind !== null) return owner.contextKind === kind ? owner.context : null;
    const context = owner.canvas.getContext(kind, options);
    if (context) {
      owner.contextKind = kind;
      owner.context = context;
    }
    return context;
  }

  closeCanvas(owner) {
    if (owner.host !== this) throw new Error("tsllvm: canvas belongs to another host");
    if (owner.closed) return;
    owner.closed = true;
    let gpuFailure, gpuFailed = false;
    if (owner.gpuCanvasLease) {
      try { this.gpuCanvasUnconfigure(owner.gpuCanvasLease); }
      catch (error) { gpuFailure = error; gpuFailed = true; }
    }
    for (const [id, frame] of this.frames) {
      if (frame.owner === owner) this.cancelFrame(id);
    }
    owner.resizeObserver?.disconnect();
    for (const id of owner.pointers?.keys() ?? []) {
      if (owner.canvas.hasPointerCapture?.(id)) owner.canvas.releasePointerCapture(id);
    }
    owner.pointers?.clear();
    owner.textInput?.remove();
    if (owner.windowHandle) {
      this.release(owner.windowHandle);
      owner.windowHandle = 0;
      owner.events = [];
    }
    for (const [id, listener] of this.listeners) {
      if (listener.owner === owner && !listener.transition) this.unlisten(0, "", id);
    }
    this.canvases.delete(owner);
    for (const mode of Object.keys(CANVAS_MODES)) {
      this.canvasMode(owner, mode, false).catch(error => console.error(error));
    }
    this.releaseCanvas(owner);
    if (owner.created) owner.canvas.remove();
    owner.context = null;
    owner.onClose?.();
    if (this.gfxOwner === owner) {
      this.gfxOwner = null;
      this.canvas = null;
      this.gl = null;
      this.objects = [null];
      this.free = [];
      this.locations = [null];
      this.freeLocations = [];
      this.uniformsOf.clear();
      this.deletedProgram = 0;
    }
    if (gpuFailed) throw gpuFailure;
  }

  releaseCanvas(owner) {
    if (owner.closed && owner.leases === 0 && owner.canvas[CANVAS_OWNER] === owner)
      delete owner.canvas[CANVAS_OWNER];
  }

  ownsCanvasMode(owner, property) {
    const root = owner.canvas.getRootNode?.() ?? document;
    return root[property] === owner.canvas;
  }

  canvasMode(owner, mode, on) {
    if (owner.host !== this || (owner.closed && on))
      return Promise.reject(new Error("tsllvm: canvas is closed or foreign"));
    const config = CANVAS_MODES[mode];
    if (!config) return Promise.reject(new Error("tsllvm: unknown canvas mode"));
    owner.modeWanted.set(mode, on);
    const existing = owner.transitions.get(mode);
    if (existing) return existing;
    if (this.ownsCanvasMode(owner, config[0]) === on) return Promise.resolve();
    if (on && document[config[0]])
      return Promise.reject(new Error(`tsllvm: another element owns ${mode}`));
    const transitions = document[CANVAS_TRANSITIONS] ??= new Map();
    const previous = transitions.get(mode);
    if (previous) {
      owner.leases++;
      const retry = previous.transitions.get(mode).catch(() => {}).then(() => {
        owner.transitions.delete(mode);
        return this.canvasMode(owner, mode, !owner.closed && owner.modeWanted.get(mode));
      }).finally(() => {
        owner.leases--;
        this.releaseCanvas(owner);
      });
      owner.transitions.set(mode, retry);
      return retry;
    }
    transitions.set(mode, owner);
    owner.leases++;
    const transition = async () => {
      let wanted = on;
      for (;;) {
        await this.changeCanvasMode(owner, config, wanted);
        const next = !owner.closed && owner.modeWanted.get(mode);
        if (next === wanted) return;
        wanted = next;
      }
    };
    const result = transition().finally(() => {
      transitions.delete(mode);
      owner.transitions.delete(mode);
      owner.leases--;
      this.releaseCanvas(owner);
      this.guard(() => this.turn());
    });
    owner.transitions.set(mode, result);
    return result;
  }

  changeCanvasMode(owner, config, on) {
    const [property, request, exit, change, error] = config;
    if (this.ownsCanvasMode(owner, property) === on) return Promise.resolve();
    if (on && document[property])
      return Promise.reject(new Error(`tsllvm: another element owns ${property}`));
    return new Promise((resolve, reject) => {
      const changed = Symbol(change), failed = Symbol(error);
      const done = (failure) => {
        this.unlisten(0, "", changed);
        this.unlisten(0, "", failed);
        if (failure) reject(failure);
        else resolve();
      };
      this.addListener(changed, document, change, () => {
        if (this.ownsCanvasMode(owner, property) === on) done();
      }, false, owner, true);
      this.addListener(failed, document, error, () => done(new Error(`tsllvm: ${request} failed`)), false, owner, true);
      try {
        const result = on ? owner.canvas[request]() : document[exit]();
        if (result && typeof result.then === "function") {
          this.unlisten(0, "", changed);
          this.unlisten(0, "", failed);
          result.then(() => done(), done);
        }
      } catch (failure) {
        done(failure);
      }
    });
  }

  listenOwned(owner, node, type, callback, options) {
    if (owner.closed || owner.host !== this) throw new Error("tsllvm: canvas is closed or foreign");
    const id = Symbol(type);
    const f = (event) => {
      if (owner.closed || this.finished) return;
      if (this.depth > 0) callback(event);
      else this.guard(() => callback(event));
    };
    this.addListener(id, node, type, f, options, owner);
    return id;
  }

  // The canvas is sized twice over: its CSS size is the screen raylib
  // draws in, and its backing store is that times the scale, which is the
  // device's pixel ratio where the program asked for high DPI. Input
  // arrives in CSS pixels and is scaled to the screen, so a canvas the page
  // has stretched or shrunk still reports where in the screen it was hit.
  canvasInit(width, height, scale) {
    if (this.gfxOwner) return false;
    const owner = this.openCanvas(width, height, scale);
    this.gfxOwner = owner;
    this.canvas = owner.canvas;
    this.scale = scale || 1;
    this.logical = { w: width, h: height };
    try {
      this.canvas.tabIndex = 0;
      this.cursorName = "default";
      this.gl = this.canvasContext(owner, "webgl2", {
        alpha: false,
        antialias: false,
        depth: true,
        stencil: false,
        premultipliedAlpha: false,
        preserveDrawingBuffer: true,
        powerPreference: "high-performance",
      });
      if (!this.gl) {
        this.closeCanvas(owner);
        return false;
      }
      this.listenInput();
      this.canvas.focus();
      return !owner.closed;
    } catch (error) {
      this.closeCanvas(owner);
      throw error;
    }
  }

  canvasClose() {
    if (this.gfxOwner) this.closeCanvas(this.gfxOwner);
  }

  canvasResize(width, height, scale) {
    if (!this.canvas) return;
    this.scale = scale || 1;
    this.canvasSize(width, height);
  }

  canvasSize(width, height) {
    this.logical = { w: width, h: height };
    this.sizeCanvas(this.gfxOwner, width, height, this.scale);
  }

  gamepad(pad) {
    const pads = navigator.getGamepads ? navigator.getGamepads() : [];
    return pads[pad] ?? null;
  }

  // The pads in the standard mapping, as floats the platform reads: per pad
  // connected, the button count, the axis count, sixteen buttons pressed or
  // not and eight axes. A pad the browser knows in another mapping is left
  // disconnected rather than misread.
  gamepads(state, slots) {
    const pads = navigator.getGamepads ? navigator.getGamepads() : [];
    const v = this.view();
    const words = 27;
    for (let i = 0; i < slots; i++) {
      const at = state + i * words * 4;
      const pad = pads[i];
      const ok = pad && pad.connected && pad.mapping === "standard";
      v.setFloat32(at, ok ? 1 : 0, true);
      v.setFloat32(at + 4, ok ? pad.buttons.length : 0, true);
      v.setFloat32(at + 8, ok ? pad.axes.length : 0, true);
      for (let j = 0; j < 16; j++) v.setFloat32(at + 12 + 4 * j, ok && pad.buttons[j]?.pressed ? 1 : 0, true);
      for (let j = 0; j < 8; j++) v.setFloat32(at + 76 + 4 * j, ok && j < pad.axes.length ? pad.axes[j] : 0, true);
    }
    return Math.min(slots, pads.length);
  }

  // A file the page puts into the volume, directories made on the way.
  putFile(path, bytes) {
    const parts = path.split("/").filter((p) => p.length && p !== ".");
    const name = parts.pop();
    let dir = this.root;
    for (const p of parts) {
      let next = dir.entries.get(p);
      if (!next || next.kind !== "dir") {
        next = this.mkdir();
        dir.entries.set(p, next);
      }
      dir = next;
    }
    const node = this.mkfile();
    node.write(0, bytes);
    dir.entries.set(name, node);
  }

  // The page's input events, written into raylib through the exports. Not
  // `listen`: that name is the DOM's registration below, and a class has one
  // method per name, so this was silently the other one for a while and no
  // key or click reached the program in a page.
  listenInput() {
    const c = this.canvas;
    const owner = this.gfxOwner;
    const x = this.exports;
    const at = (e) => {
      const r = c.getBoundingClientRect();
      const sx = this.logical.w / r.width;
      const sy = this.logical.h / r.height;
      return [(e.clientX - r.left) * sx, (e.clientY - r.top) * sy];
    };
    const on = (target, name, f, opts) => this.listenOwned(owner, target, name, f, opts);
    on(c, "keydown", (e) => {
      const key = KEYS[e.code] ?? 0;
      if (key) x.tsllvm_key(key, 1, e.repeat ? 1 : 0);
      if (e.key.length === 1 && !e.ctrlKey && !e.metaKey) x.tsllvm_char(e.key.codePointAt(0));
      if (PREVENT.has(e.code) || e.ctrlKey) e.preventDefault();
    });
    on(c, "keyup", (e) => {
      const key = KEYS[e.code] ?? 0;
      if (key) x.tsllvm_key(key, 0, 0);
    });
    on(c, "mousedown", (e) => {
      c.focus();
      if (owner.closed) return;
      const [px, py] = at(e);
      x.tsllvm_mouse_move(px, py, e.movementX, e.movementY);
      x.tsllvm_mouse_button(e.button, 1);
      e.preventDefault();
    });
    on(window, "mouseup", (e) => { x.tsllvm_mouse_button(e.button, 0); });
    on(c, "mousemove", (e) => {
      const [px, py] = at(e);
      x.tsllvm_mouse_move(px, py, e.movementX, e.movementY);
    });
    on(c, "wheel", (e) => {
      x.tsllvm_wheel(e.deltaX / 100, -e.deltaY / 100);
      e.preventDefault();
    }, { passive: false });
    on(c, "contextmenu", (e) => e.preventDefault());
    const touches = (e, action) => {
      const list = e.touches;
      for (let i = 0; i < list.length && i < 8; i++) {
        const [px, py] = at(list[i]);
        x.tsllvm_touch_point(i, list[i].identifier, px, py, 1);
      }
      x.tsllvm_touch_count(list.length, action);
      e.preventDefault();
    };
    on(c, "touchstart", (e) => touches(e, 1), { passive: false });
    on(c, "touchmove", (e) => touches(e, 2), { passive: false });
    on(c, "touchend", (e) => touches(e, 0), { passive: false });
    on(c, "touchcancel", (e) => touches(e, 3), { passive: false });
    on(c, "focus", () => x.tsllvm_focus(1));
    on(c, "blur", () => x.tsllvm_focus(0));
    on(window, "focus", () => x.tsllvm_focus(document.activeElement === c ? 1 : 0));
    on(window, "blur", () => x.tsllvm_focus(0));
    on(document, "pointerlockchange", () => x.tsllvm_pointer_lock(this.ownsCanvasMode(owner, "pointerLockElement") ? 1 : 0));
    on(document, "fullscreenchange", () => {
      const on = this.ownsCanvasMode(owner, "fullscreenElement");
      x.tsllvm_fullscreen_change(on ? 1 : 0);
      if (on) {
        this.canvasSize(screen.width, screen.height);
        x.tsllvm_resize(screen.width, screen.height);
      }
    });
    on(window, "paste", (e) => { this.clipboard = e.clipboardData?.getData("text") ?? ""; });
    // Files dropped on the canvas go into the volume under `/drop/` and the
    // paths to the platform, which is what `LoadDroppedFiles` answers.
    on(c, "dragover", (e) => e.preventDefault());
    on(c, "drop", (e) => {
      e.preventDefault();
      const files = Array.from(e.dataTransfer?.files ?? []);
      if (!files.length) return;
      Promise.all(files.map(async (f) => {
        const bytes = new Uint8Array(await f.arrayBuffer());
        if (!owner.closed && !this.finished) this.putFile(`/drop/${f.name}`, bytes);
        return `/drop/${f.name}`;
      })).then((paths) => {
        this.guard(() => {
          if (owner.closed) return this.turn();
          const bytes = new TextEncoder().encode(paths.join("\0") + "\0");
          const ptr = this.exports.tsllvm_drop_room(bytes.length);
          if (ptr === 0) throw new Error("tsllvm: no room for the dropped paths");
          new Uint8Array(this.memory.buffer, ptr, bytes.length).set(bytes);
          this.exports.tsllvm_drop(paths.length, bytes.length);
          return this.turn();
        });
      }, (error) => {
        this.guard(() => {
          if (!owner.closed) throw error;
          return this.turn();
        });
      });
    });
  }

  // ---------------------------------------------------------------- fetch

  // `fetch` is the page's, and what crosses is a request in pieces and a
  // response through the exports in `runtime/fetch_web.c`. The program's own
  // `Response` is built there from the head this hands over, so what a page
  // adds is the connection pool, the cache, HTTP/2 and the cookie jar it
  // already has, and nothing of the object model.
  fetchOf(id) { return this.fetches.get(id); }

  fetchBegin(id, url, method, follow) {
    this.fetches.set(id, {
      url,
      method,
      follow,
      headers: new Headers(),
      body: null,
      controller: new AbortController(),
      paused: false,
      resume: null,
    });
  }

  // The consumer's appetite, which is the page's reader stopping where a
  // program stopped reading `response.body`.
  fetchPull(id, on) {
    const f = this.fetchOf(id);
    if (!f) return;
    f.paused = !on;
    if (on && f.resume) {
      const resume = f.resume;
      f.resume = null;
      resume();
    }
  }

  fetchAbort(id) {
    const f = this.fetchOf(id);
    if (!f) return;
    f.controller.abort();
    // Aborting the reader cannot wake a task parked on consumer demand.
    this.fetchPull(id, true);
  }

  fetchClose(id) {
    this.fetchAbort(id);
    this.fetches.delete(id);
  }

  // Bytes into the room the module hands out, since a page may not allocate
  // in the module's memory. The view is taken after the call, because that
  // call is what may have grown the memory under it.
  fetchGive(id, bytes) {
    const ptr = this.exports.tsllvm_fetch_room(id, bytes.length);
    if (ptr === 0) throw new Error("tsllvm: no room for a fetch of that size");
    new Uint8Array(this.memory.buffer, ptr, bytes.length).set(bytes);
  }

  // What a failure says, which is node's words rather than the browser's:
  // `fetch failed` for everything but a URL that will not parse, and that one
  // named the way node names it. The browser's own reason is more use than
  // either and has nowhere to go here, node putting its detail on a `cause`
  // this runtime has no field for, so it goes to the console.
  fetchWhy(f, e) {
    if (e && e.name === "AbortError") return "This operation was aborted";
    console.warn(`tsllvm: fetch ${f.url} failed`, e);
    try {
      new URL(f.url, location.href);
    } catch {
      return `Failed to parse URL from ${f.url}`;
    }
    return "fetch failed";
  }

  async fetchSend(id) {
    const f = this.fetchOf(id);
    if (!f) return;
    // What keeps the page from deciding the program is over while a request
    // it made is still out, which is what an open socket does elsewhere.
    this.pending++;
    try {
      const res = await fetch(f.url, {
        method: f.method,
        headers: f.headers,
        body: f.body,
        redirect: f.follow ? "follow" : "manual",
        signal: f.controller.signal,
      });
      const head = [res.statusText, res.url];
      for (const [name, value] of res.headers) head.push(`${name}: ${value}`);
      const bytes = new TextEncoder().encode(head.join("\n"));
      this.fetchInto(id, () => {
        this.fetchGive(id, bytes);
        this.exports.tsllvm_fetch_head(id, res.status, bytes.length, res.redirected ? 1 : 0);
      });
      // A response with no body at all ends in the same turn its head does,
      // so a program that reads it sees a message complete rather than one
      // still filling: a 204 has no body to disturb and `bodyUsed` stays
      // false, which is what node answers and what a socket answers here.
      const reader = res.body?.getReader();
      if (!reader) {
        this.fetchInto(id, () => this.exports.tsllvm_fetch_end(id));
        return;
      }
      while (this.fetches.has(id) && !this.finished) {
        const { done, value } = await reader.read();
        if (done) break;
        this.fetchInto(id, () => {
          this.fetchGive(id, value);
          this.exports.tsllvm_fetch_chunk(id, value.length);
        });
        if (f.paused) await new Promise((resume) => { f.resume = resume; });
      }
      this.fetchInto(id, () => this.exports.tsllvm_fetch_end(id));
    } catch (e) {
      // The browser's own words for what it would not do: a network error, a
      // policy, or the abort the program asked for, which the module has
      // already reported to itself and forgotten this id for.
      const why = new TextEncoder().encode(this.fetchWhy(f, e));
      this.fetchInto(id, () => {
        this.fetchGive(id, why);
        this.exports.tsllvm_fetch_failed(id, why.length);
      });
    } finally {
      this.pending--;
      if (!this.finished) this.guard(() => this.turn());
    }
  }

  // One delivery into the module and the turn that follows it, which is what
  // every other thing the page calls back into does.
  fetchInto(id, f) {
    if (!this.fetches.has(id) || this.finished) return;
    this.guard(() => {
      f();
      return this.turn();
    });
  }

  // ------------------------------------------------------------ websocket

  // `WebSocket` is the page's, held by number, and what crosses is a message
  // each way: out through the import with its bytes, in through the exports
  // in `runtime/ws_web.c` with the bytes in a room the module hands out.
  // The page's socket is kept at `arraybuffer` whatever the program said,
  // so the bytes cross once and the module makes the `Blob` or the buffer.
  wsOpen(id, url, protocols) {
    let ws;
    try {
      const list = protocols === null ? [] : protocols.split(",").map((s) => s.trim()).filter((s) => s.length > 0);
      ws = list.length ? new WebSocket(url, list) : new WebSocket(url);
    } catch (e) {
      console.warn(`tsllvm: new WebSocket(${url}) failed`, e);
      return 1;
    }
    ws.binaryType = "arraybuffer";
    // An open socket keeps the page from deciding the program is over,
    // which is what a watched descriptor does elsewhere.
    this.pending++;
    this.sockets.set(id, ws);
    const into = (f) => {
      if (!this.sockets.has(id) || this.finished) return;
      this.guard(() => this.after(f(), () => this.turn()));
    };
    const enc = new TextEncoder();
    ws.addEventListener("open", () => into(() =>
      this.exports.tsllvm_ws_open(id, this.wsGive(enc.encode(`${ws.protocol}\n${ws.extensions}`)))));
    ws.addEventListener("message", (e) => into(() => {
      const text = typeof e.data === "string";
      const bytes = text ? enc.encode(e.data) : new Uint8Array(e.data);
      return this.exports.tsllvm_ws_message(id, this.wsGive(bytes), text ? 0 : 1);
    }));
    ws.addEventListener("error", () => into(() => this.exports.tsllvm_ws_error(id)));
    ws.addEventListener("close", (e) => {
      if (!this.sockets.has(id)) return;
      this.sockets.delete(id);
      this.pending--;
      if (this.finished) return;
      this.guard(() => this.after(
        this.exports.tsllvm_ws_close(id, e.code, this.wsGive(enc.encode(e.reason)), e.wasClean ? 1 : 0),
        () => this.turn()));
    });
    return 0;
  }

  wsGive(bytes) {
    const ptr = this.exports.tsllvm_ws_room(bytes.length);
    if (ptr === 0) throw new Error("tsllvm: no room for a WebSocket message that size");
    new Uint8Array(this.memory.buffer, ptr, bytes.length).set(bytes);
    return bytes.length;
  }

  wsSend(id, ptr, len, binary) {
    const ws = this.sockets.get(id);
    if (!ws) return;
    if (binary) ws.send(this.bytes().slice(ptr, ptr + len));
    else ws.send(this.text(ptr, len));
  }

  // The browser's own rules about codes: 1000 or 3000 to 4999, and anything
  // else is its `InvalidAccessError`, which comes back as 1 for the module
  // to throw by name.
  wsClose(id, code, reason) {
    const ws = this.sockets.get(id);
    if (!ws) return 0;
    try {
      if (code === 0) ws.close();
      else if (reason === null) ws.close(code);
      else ws.close(code, reason);
    } catch (e) {
      return 1;
    }
    return 0;
  }

  // ---------------------------------------------------------------- audio

  // The device is a context and one worklet node in it. The worklet runs on
  // the audio thread and the mixer on this one, so the node asks by message
  // and this answers with what `tsllvm_audio_pull` mixed; `PULL` below is
  // the other half. The node is connected once its module has loaded, which
  // is asynchronous where opening a device is not: what plays before then
  // starts that much later, and nothing is lost.
  audioOpen(channels, rate, chunk) {
    const Context = globalThis.AudioContext ?? globalThis.webkitAudioContext;
    if (!Context || typeof AudioWorkletNode === "undefined") return 0;
    let ctx;
    try {
      ctx = new Context(rate > 0 ? { latencyHint: "interactive", sampleRate: rate } : { latencyHint: "interactive" });
    } catch {
      return 0;
    }
    // A page outside a secure context has a context and no worklet.
    if (!ctx.audioWorklet) {
      ctx.close();
      return 0;
    }
    const a = { ctx, node: null, channels, chunk, running: false, depth: 0, dry: 0, pulls: 0, trace: null };
    this.audio = a;
    const url = URL.createObjectURL(new Blob([PULL], { type: "text/javascript" }));
    ctx.audioWorklet.addModule(url).then(() => {
      URL.revokeObjectURL(url);
      if (this.audio !== a) return;
      a.node = new AudioWorkletNode(ctx, "tsllvm-pull", {
        numberOfInputs: 0,
        numberOfOutputs: 1,
        outputChannelCount: [channels],
        processorOptions: { channels, chunk },
      });
      a.node.port.onmessage = (e) => this.audioPull(a, e.data);
      a.node.connect(ctx.destination);
    }, (e) => console.warn("tsllvm: the audio worklet did not load", e));
    // A page may not make a sound before someone has touched it, and a
    // context made before then waits, suspended, for the first key or click.
    const wake = () => {
      if (this.audio === a && a.running) ctx.resume().catch(() => {});
    };
    for (const name of ["pointerdown", "keydown", "touchend"]) window.addEventListener(name, wake, { capture: true });
    ctx.addEventListener("statechange", () => {
      if (ctx.state === "running" || ctx.state === "closed") {
        for (const name of ["pointerdown", "keydown", "touchend"]) window.removeEventListener(name, wake, { capture: true });
      }
    });
    if (this.trace === "audio") {
      a.trace = setInterval(() => {
        const ms = (frames) => (1000 * frames / ctx.sampleRate).toFixed(1);
        const line = `audio: ${ctx.state}, ${ctx.sampleRate} Hz, queued ${a.depth} frames (${ms(a.depth)} ms), ` +
          `ran dry ${a.dry} times, ${a.pulls} pulls, context ${(1000 * (ctx.baseLatency ?? 0)).toFixed(1)} ms, ` +
          `output ${(1000 * (ctx.outputLatency ?? 0)).toFixed(1)} ms\n`;
        this.write(2, new TextEncoder().encode(line));
      }, 1000);
    }
    return ctx.sampleRate;
  }

  // Started and stopped the way miniaudio means it: what was queued before
  // a stop is dropped rather than played on the next start.
  audioRun(on) {
    const a = this.audio;
    if (!a) return;
    a.running = on;
    a.node?.port.postMessage(null);
    if (on) a.ctx.resume().catch(() => {});
    else a.ctx.suspend().catch(() => {});
  }

  audioClose() {
    const a = this.audio;
    if (!a) return;
    this.audio = null;
    if (a.trace !== null) clearInterval(a.trace);
    a.node?.disconnect();
    a.ctx.close().catch(() => {});
  }

  // A number is a request for one chunk, carrying how many frames the
  // worklet had queued when it asked, which is the delay the chunk will
  // play after; "dry" is the worklet having run out and raised its mark.
  audioPull(a, msg) {
    if (msg === "dry") {
      a.dry++;
      return;
    }
    if (this.audio !== a || !a.running) return;
    a.depth = msg;
    a.pulls++;
    let samples = null;
    this.guard(() => {
      const ptr = this.exports.tsllvm_audio_pull(a.chunk);
      if (ptr !== 0) samples = new Float32Array(this.memory.buffer, ptr, a.chunk * a.channels).slice();
    });
    if (samples === null) samples = new Float32Array(a.chunk * a.channels);
    a.node.port.postMessage(samples, [samples.buffer]);
  }

  // ------------------------------------------------------------------ dom

  // The page's values, held by number for a module that cannot hold one.
  //
  // `runtime/dom.c` is the other half: a handle there is a counted object
  // with an index in it, and its drop is `release` here, so an element a
  // program stops holding is one this table stops holding. Index 0 is the
  // `null` a nullable member answers and is never taken.
  checked(imports, unchecked = []) {
    return Object.fromEntries(Object.entries(imports).map(([name, call]) => [name,
      unchecked.includes(name) ? call : (...args) => {
        const error = args.pop();
        try {
          return call(...args);
        } catch (value) {
          if (value instanceof ExitStatus || value instanceof WebAssembly.Exception) throw value;
          const len = this.giveError(value);
          this.view().setInt32(error, len, true);
          return 0;
        }
      },
    ]));
  }

  giveError(error) {
    let type = "Error", name = "Error", message;
    try {
      if (typeof DOMException !== "undefined" && error instanceof DOMException) type = "DOMException";
      for (const [ctor, tag] of [[EvalError, "EvalError"], [RangeError, "RangeError"],
        [ReferenceError, "ReferenceError"], [SyntaxError, "SyntaxError"], [TypeError, "TypeError"],
        [URIError, "URIError"], [AggregateError, "AggregateError"]]) {
        if (error instanceof ctor) { type = tag; break; }
      }
      if (error?.name !== undefined) name = String(error.name);
      message = error?.message === undefined ? String(error) : String(error.message);
    } catch {
      message = "browser exception could not be described";
    }
    return this.giveStrings([type, name, message]);
  }

  hold(value) {
    if (value === null || value === undefined) return 0;
    const idx = this.spare.pop() ?? this.values.length;
    this.values[idx] = value;
    return idx;
  }

  value(idx) { return idx === 0 ? null : this.values[idx] ?? null; }

  release(idx) {
    if (idx === 0) return;
    this.values[idx] = null;
    this.spare.push(idx);
  }

  // A string answered, which goes through the room the module hands out:
  // this is the one place a page writes into the module's memory, and it is
  // the module it asks for the room, so nothing here decides where.
  give(text) {
    if (text === null || text === undefined) return -1;
    const bytes = new TextEncoder().encode(String(text));
    const ptr = this.exports.tsllvm_dom_room(bytes.length);
    if (ptr === 0) throw new Error("tsllvm: no room for a string that size");
    new Uint8Array(this.memory.buffer, ptr, bytes.length).set(bytes);
    return bytes.length;
  }

  // A listener, by the number the module gave it. The event is held for the
  // call and released after it unless the program kept it, and a turn runs
  // after every one, exactly as it does after an input event.
  listen(target, type, id, once) {
    const node = this.value(target);
    if (!node) return;
    const f = (event) => {
      if (once) this.listeners.delete(id);
      if (this.finished) return;
      // Dispatched by the program itself, `button.click()` inside one of
      // its own calls: the module is running, so the listener runs inside
      // that call and no turn is due until it returns. Scheduling one here
      // ran the loop empty and ended the program mid-call.
      if (this.depth > 0) {
        this.domCall("tsllvm_dom_fire", id, this.hold(event), -1, 0, false, true);
        return;
      }
      this.guard(() => this.after(this.domCall("tsllvm_dom_fire", id, this.hold(event)), () => this.turn()));
    };
    this.addListener(id, node, type, f, { once: once !== 0 });
  }

  addListener(id, node, type, f, options, owner = null, transition = false) {
    node.addEventListener(type, f, options);
    this.listeners.set(id, { node, type, f, options, owner, transition });
  }

  // An observer's callback, which is a listener fired with a list: the
  // entries go through the room and the observer crosses as a handle, and
  // a turn runs after it as after any delivery. A `MutationObserver`'s
  // callback is a microtask of the page's, so it never arrives while the
  // module is running; a `ResizeObserver`'s is the rendering step's.
  notify(id, list, obj) {
    if (this.finished) return;
    const deliver = (nested = false) => {
      const len = this.giveValues(list);
      return this.domCall("tsllvm_dom_notify", id, this.hold(obj), len, 0, false, nested);
    };
    if (this.depth > 0) {
      deliver(true);
      return;
    }
    this.guard(() => this.after(deliver(), () => this.turn()));
  }

  domCall(name, id, value = 0, len = -1, time = 0, consume = false, nested = false) {
    const call = this.exports.tsllvm_dom_prepare(id, value, len, consume ? 1 : 0);
    if (!call) return;
    const release = () => this.exports.tsllvm_dom_release(call);
    if (nested) {
      const sp = this.sp?.value;
      this.depth++;
      try {
        return this.syncExports[name](call, time);
      } finally {
        this.depth--;
        if (this.sp) this.sp.value = sp;
        release();
      }
    }
    let answer;
    try {
      answer = this.exports[name](call, time);
    } catch (e) {
      release();
      throw e;
    }
    if (answer && typeof answer.then === "function") return answer.finally(release);
    release();
    return answer;
  }

  unlisten(target, type, id) {
    const had = this.listeners.get(id);
    if (!had) return;
    had.node.removeEventListener(had.type, had.f, had.options);
    this.listeners.delete(id);
  }

  observer(make, id) {
    let obj;
    try {
      obj = make();
    } catch (e) {
      this.exports.tsllvm_dom_forget(id);
      throw e;
    }
    this.observers.set(obj, id);
    this.observerFinalizers.register(obj, id, obj);
    return obj;
  }

  disposeObserver(idx) {
    const obj = this.value(idx);
    const id = this.observers.get(obj);
    if (id === undefined) return;
    obj.disconnect();
    this.armed.delete(obj);
    this.observers.delete(obj);
    this.disposedObservers.add(obj);
    this.observerFinalizers.unregister(obj);
    this.exports.tsllvm_dom_forget(id);
  }

  // A sequence answered, through the same room: a count, then each item as
  // its length and bytes, or as the index this holds it under.
  giveStrings(list) {
    if (list === null || list === undefined) return -1;
    const enc = new TextEncoder();
    const parts = Array.from(list, (t) => enc.encode(String(t)));
    let total = 4;
    for (const p of parts) total += 4 + p.length;
    const ptr = this.exports.tsllvm_dom_room(total);
    if (ptr === 0) throw new Error("tsllvm: no room for a list that size");
    const view = new DataView(this.memory.buffer, ptr, total);
    const bytes = new Uint8Array(this.memory.buffer, ptr, total);
    view.setInt32(0, parts.length, true);
    let at = 4;
    for (const p of parts) {
      view.setInt32(at, p.length, true);
      at += 4;
      bytes.set(p, at);
      at += p.length;
    }
    return total;
  }

  giveValues(list) {
    if (list === null || list === undefined) return -1;
    const items = Array.from(list);
    const total = 4 + 4 * items.length;
    const ptr = this.exports.tsllvm_dom_room(total);
    if (ptr === 0) throw new Error("tsllvm: no room for a list that size");
    const view = new DataView(this.memory.buffer, ptr, total);
    view.setInt32(0, items.length, true);
    items.forEach((v, i) => view.setInt32(4 + 4 * i, this.hold(v), true));
    return total;
  }

  // A promise the page answered, held by number until it settles, which is
  // a task of the page's own and so a turn of the program's after it. What
  // it settles with crosses by the kind the member declared; a rejection
  // crosses as the error's name and message, so the program's `catch` reads
  // the browser's own `DOMException` name.
  promise(p, kind) {
    const id = this.nextPromise++;
    Promise.prototype.then.call(Promise.resolve(p),
      (v) => this.settle(id, kind, v, null, false), (e) => this.settle(id, kind, undefined, e, true));
    this.pending++;
    return id;
  }

  settle(id, kind, v, error, failed) {
    this.pending--;
    if (this.finished) return;
    this.guard(() => {
      if (failed) {
        this.exports.tsllvm_dom_settle(id, 0, this.giveError(error), 0);
      } else if (kind === "str") {
        this.exports.tsllvm_dom_settle(id, 1, this.give(v === undefined ? null : v), 0);
      } else if (kind === "obj") {
        this.exports.tsllvm_dom_settle(id, 1, this.hold(v), 0);
      } else if (kind === "num") {
        this.exports.tsllvm_dom_settle(id, 1, 0, Number(v));
      } else {
        this.exports.tsllvm_dom_settle(id, 1, 0, 0);
      }
      return this.turn();
    });
  }

  // `requestAnimationFrame` for the program's own callback, which is a
  // listener fired once at the display's next frame. Outstanding, it keeps
  // the page from deciding the program is over, as a timer does.
  frame(id) {
    this.scheduleFrame(id, t => this.after(this.domCall("tsllvm_dom_frame", id, 0, -1, t, true), () => this.turn()), null, true);
  }

  scheduleFrame(id, callback, owner = null, dom = false) {
    if (this.frames.has(id)) throw new Error("animation frame ID is already registered");
    const frame = { handle: null, owner, dom };
    frame.handle = requestAnimationFrame((t) => {
      if (this.frames.get(id) !== frame) return;
      this.frames.delete(id);
      if (!owner) this.pending--;
      if (!this.finished && (!owner || !owner.closed)) this.guard(() => callback(t));
    });
    if (!owner) this.pending++;
    this.frames.set(id, frame);
  }

  cancelFrame(id) {
    const frame = this.frames.get(id);
    if (frame === undefined) return;
    let cancelled = false;
    try {
      cancelAnimationFrame(frame.handle);
      cancelled = true;
    } finally {
      // DOM cancellation can be retried; runtime requests have already lost
      // their C waiter and must not deliver again after cancellation fails.
      if (cancelled || !frame.dom) {
        this.frames.delete(id);
        if (!frame.owner) this.pending--;
      }
    }
  }

  // The list a variadic call was staged into, taken whole by the call.
  takeStaged() {
    const list = this.staged;
    this.staged = [];
    return list;
  }

  // ------------------------------------------------------------------- gl

  // WebGL hands out objects and GL hands out integers, so every object
  // lives in a table at the integer rlgl holds, and 0 is null both ways.
  put(obj) {
    if (obj === null) return 0;
    const id = this.free.pop() ?? this.objects.length;
    this.objects[id] = obj;
    return id;
  }
  take(id) {
    const obj = this.objects[id] ?? null;
    if (obj !== null) {
      this.objects[id] = null;
      this.free.push(id);
    }
    return obj;
  }
  obj(id) { return id === 0 ? null : this.objects[id] ?? null; }

  forgetUniforms(program) {
    const table = this.uniformsOf.get(program);
    if (!table) return;
    for (const id of table.values()) {
      if (id < 0) continue;
      this.locations[id] = null;
      this.freeLocations.push(id);
    }
    this.uniformsOf.delete(program);
  }

  glImports() {
    const self = this;
    const g = () => self.gl;
    const f32 = (ptr, n) => new Float32Array(self.memory.buffer, ptr, n);
    const i32 = (ptr, n) => new Int32Array(self.memory.buffer, ptr, n);
    const u32 = (ptr, n) => new Uint32Array(self.memory.buffer, ptr, n);
    const gen = (n, ptr, make) => {
      const out = u32(ptr, n);
      for (let i = 0; i < n; i++) out[i] = self.put(make());
    };
    const del = (n, ptr, drop) => {
      const ids = u32(ptr, n);
      for (let i = 0; i < n; i++) {
        const o = self.take(ids[i]);
        if (o) drop(o);
      }
    };
    // The view a pixel transfer goes through is decided by the GL type, and
    // the offset is in elements of that view.
    const pixels = (type, ptr) => {
      switch (type) {
        case 0x1406: return [new Float32Array(self.memory.buffer), ptr >> 2]; // FLOAT
        case 0x140B: // HALF_FLOAT
        case 0x8033: case 0x8034: case 0x8363: // UNSIGNED_SHORT_4_4_4_4, 5_5_5_1, 5_6_5
        case 0x1403: return [new Uint16Array(self.memory.buffer), ptr >> 1]; // UNSIGNED_SHORT
        case 0x1405: return [new Uint32Array(self.memory.buffer), ptr >> 2]; // UNSIGNED_INT
        default: return [new Uint8Array(self.memory.buffer), ptr];
      }
    };
    const log = (text, max, lengthPtr, ptr) => {
      const n = max > 0 ? self.writeCstr(ptr, max, text) : 0;
      if (lengthPtr) self.view().setInt32(lengthPtr, n, true);
    };
    return {
      glActiveTexture: (t) => g().activeTexture(t),
      glAttachShader: (p, s) => g().attachShader(self.obj(p), self.obj(s)),
      glBindAttribLocation: (p, i, name) => g().bindAttribLocation(self.obj(p), i, self.cstr(name)),
      glBindBuffer: (t, b) => g().bindBuffer(t, self.obj(b)),
      glBindFramebuffer: (t, b) => g().bindFramebuffer(t, self.obj(b)),
      glBindRenderbuffer: (t, b) => g().bindRenderbuffer(t, self.obj(b)),
      glBindTexture: (t, b) => g().bindTexture(t, self.obj(b)),
      glBindVertexArray: (a) => g().bindVertexArray(self.obj(a)),
      glBlendEquation: (m) => g().blendEquation(m),
      glBlendEquationSeparate: (a, b) => g().blendEquationSeparate(a, b),
      glBlendFunc: (a, b) => g().blendFunc(a, b),
      glBlendFuncSeparate: (a, b, c, d) => g().blendFuncSeparate(a, b, c, d),
      glBlitFramebuffer: (a, b, c, d, e, f, h, i, mask, filter) => g().blitFramebuffer(a, b, c, d, e, f, h, i, mask, filter),
      glBufferData: (t, size, data, usage) => {
        if (data === 0) g().bufferData(t, size, usage);
        else g().bufferData(t, self.bytes(), usage, data, size);
      },
      glBufferSubData: (t, offset, size, data) => g().bufferSubData(t, offset, self.bytes(), data, size),
      glCheckFramebufferStatus: (t) => g().checkFramebufferStatus(t),
      glClear: (m) => g().clear(m),
      glClearColor: (r, gg, b, a) => g().clearColor(r, gg, b, a),
      glClearDepthf: (d) => g().clearDepth(d),
      glColorMask: (r, gg, b, a) => g().colorMask(!!r, !!gg, !!b, !!a),
      glCompileShader: (s) => g().compileShader(self.obj(s)),
      glCompressedTexImage2D: (t, level, fmt, w, h, border, size, data) =>
        g().compressedTexImage2D(t, level, fmt, w, h, border, self.bytes(), data, size),
      glCreateProgram: () => self.put(g().createProgram()),
      glCreateShader: (t) => self.put(g().createShader(t)),
      glCullFace: (m) => g().cullFace(m),
      glDeleteBuffers: (n, p) => del(n, p, (o) => g().deleteBuffer(o)),
      glDeleteFramebuffers: (n, p) => del(n, p, (o) => g().deleteFramebuffer(o)),
      glDeleteProgram: (p) => {
        const o = self.obj(p);
        if (!o || self.deletedProgram === p) return;
        g().deleteProgram(o);
        // Deleting the current program defers destruction until it is
        // unbound; its uniform locations must remain usable meanwhile.
        if (g().getParameter(g().CURRENT_PROGRAM) === o) self.deletedProgram = p;
        else {
          self.take(p);
          self.forgetUniforms(o);
        }
      },
      glDeleteRenderbuffers: (n, p) => del(n, p, (o) => g().deleteRenderbuffer(o)),
      glDeleteShader: (s) => { const o = self.take(s); if (o) g().deleteShader(o); },
      glDeleteTextures: (n, p) => del(n, p, (o) => g().deleteTexture(o)),
      glDeleteVertexArrays: (n, p) => del(n, p, (o) => g().deleteVertexArray(o)),
      glDepthFunc: (f) => g().depthFunc(f),
      glDepthMask: (m) => g().depthMask(!!m),
      glDetachShader: (p, s) => g().detachShader(self.obj(p), self.obj(s)),
      glDisable: (c) => g().disable(c),
      glDisableVertexAttribArray: (i) => g().disableVertexAttribArray(i),
      glDrawArrays: (m, first, count) => g().drawArrays(m, first, count),
      glDrawArraysInstanced: (m, first, count, n) => g().drawArraysInstanced(m, first, count, n),
      glDrawBuffers: (n, p) => g().drawBuffers(Array.from(u32(p, n))),
      glDrawElements: (m, count, type, offset) => g().drawElements(m, count, type, offset),
      glDrawElementsInstanced: (m, count, type, offset, n) => g().drawElementsInstanced(m, count, type, offset, n),
      glEnable: (c) => g().enable(c),
      glEnableVertexAttribArray: (i) => g().enableVertexAttribArray(i),
      glFramebufferRenderbuffer: (t, a, rt, rb) => g().framebufferRenderbuffer(t, a, rt, self.obj(rb)),
      glFramebufferTexture2D: (t, a, tt, tex, level) => g().framebufferTexture2D(t, a, tt, self.obj(tex), level),
      glFrontFace: (m) => g().frontFace(m),
      glGenBuffers: (n, p) => gen(n, p, () => g().createBuffer()),
      glGenerateMipmap: (t) => g().generateMipmap(t),
      glGenFramebuffers: (n, p) => gen(n, p, () => g().createFramebuffer()),
      glGenRenderbuffers: (n, p) => gen(n, p, () => g().createRenderbuffer()),
      glGenTextures: (n, p) => gen(n, p, () => g().createTexture()),
      glGenVertexArrays: (n, p) => gen(n, p, () => g().createVertexArray()),
      glGetAttribLocation: (p, name) => g().getAttribLocation(self.obj(p), self.cstr(name)),
      glGetError: () => g().getError(),
      glGetFloatv: (pname, out) => {
        const v = g().getParameter(pname);
        if (typeof v === "number") f32(out, 1)[0] = v;
        else if (v && v.length !== undefined) f32(out, v.length).set(v);
      },
      // An attachment's name is the object itself in WebGL, and rlgl wants
      // the integer it holds that object under, which the table answers.
      glGetFramebufferAttachmentParameteriv: (t, a, pname, out) => {
        const v = g().getFramebufferAttachmentParameter(t, a, pname);
        i32(out, 1)[0] = typeof v === "number" ? v : v ? Math.max(0, self.objects.indexOf(v)) : 0;
      },
      glGetIntegerv: (pname, out) => {
        const v = g().getParameter(pname);
        if (typeof v === "number") i32(out, 1)[0] = v;
        else if (typeof v === "boolean") i32(out, 1)[0] = v ? 1 : 0;
        else if (v && v.length !== undefined) i32(out, v.length).set(v);
        else i32(out, 1)[0] = v ? self.objects.indexOf(v) : 0;
      },
      glGetProgramInfoLog: (p, max, lengthPtr, ptr) => log(g().getProgramInfoLog(self.obj(p)) ?? "", max, lengthPtr, ptr),
      glGetProgramiv: (p, pname, out) => {
        const o = self.obj(p);
        let v;
        if (pname === 0x8B84) v = (g().getProgramInfoLog(o) ?? "").length + 1; // INFO_LOG_LENGTH
        else v = g().getProgramParameter(o, pname);
        i32(out, 1)[0] = typeof v === "boolean" ? (v ? 1 : 0) : v;
      },
      glGetShaderInfoLog: (s, max, lengthPtr, ptr) => log(g().getShaderInfoLog(self.obj(s)) ?? "", max, lengthPtr, ptr),
      glGetShaderiv: (s, pname, out) => {
        const o = self.obj(s);
        let v;
        if (pname === 0x8B84) v = (g().getShaderInfoLog(o) ?? "").length + 1;
        else v = g().getShaderParameter(o, pname);
        i32(out, 1)[0] = typeof v === "boolean" ? (v ? 1 : 0) : v;
      },
      getString: (name, buf, cap) => {
        const gl = g();
        let text;
        switch (name) {
          case 0x1F00: text = gl.getParameter(gl.VENDOR); break;
          case 0x1F01: text = gl.getParameter(gl.RENDERER); break;
          case 0x1F02: text = "OpenGL ES 3.0 (" + gl.getParameter(gl.VERSION) + ")"; break;
          case 0x8B8C: text = "OpenGL ES GLSL ES 3.00 (" + gl.getParameter(gl.SHADING_LANGUAGE_VERSION) + ")"; break;
          default: text = (gl.getSupportedExtensions() ?? []).join(" ");
        }
        self.writeCstr(buf, cap, String(text));
      },
      glGetUniformLocation: (p, name) => {
        const o = self.obj(p);
        const key = self.cstr(name);
        let table = self.uniformsOf.get(o);
        if (!table) {
          table = new Map();
          self.uniformsOf.set(o, table);
        }
        if (table.has(key)) return table.get(key);
        const loc = g().getUniformLocation(o, key);
        const id = loc === null ? -1 : self.freeLocations.pop() ?? self.locations.length;
        if (id >= 0) self.locations[id] = loc;
        table.set(key, id);
        return id;
      },
      glLineWidth: (w) => g().lineWidth(w),
      glLinkProgram: (p) => {
        const o = self.obj(p);
        g().linkProgram(o);
        self.forgetUniforms(o);
      },
      glPixelStorei: (pname, v) => g().pixelStorei(pname, v),
      glReadPixels: (x, y, w, h, fmt, type, ptr) => {
        const [view, offset] = pixels(type, ptr);
        g().readPixels(x, y, w, h, fmt, type, view, offset);
      },
      glRenderbufferStorage: (t, fmt, w, h) => g().renderbufferStorage(t, fmt, w, h),
      glScissor: (x, y, w, h) => g().scissor(x, y, w, h),
      glShaderSource: (s, count, strings, lengths) => {
        const v = self.view();
        let source = "";
        for (let i = 0; i < count; i++) {
          const ptr = v.getUint32(strings + 4 * i, true);
          const len = lengths ? v.getInt32(lengths + 4 * i, true) : -1;
          source += len < 0 ? self.cstr(ptr) : new TextDecoder().decode(self.bytes().subarray(ptr, ptr + len));
        }
        g().shaderSource(self.obj(s), source);
      },
      glTexImage2D: (t, level, internal, w, h, border, fmt, type, ptr) => {
        if (ptr === 0) g().texImage2D(t, level, internal, w, h, border, fmt, type, null);
        else {
          const [view, offset] = pixels(type, ptr);
          g().texImage2D(t, level, internal, w, h, border, fmt, type, view, offset);
        }
      },
      glTexParameterf: (t, pname, v) => g().texParameterf(t, pname, v),
      glTexParameteri: (t, pname, v) => g().texParameteri(t, pname, v),
      glTexSubImage2D: (t, level, x, y, w, h, fmt, type, ptr) => {
        const [view, offset] = pixels(type, ptr);
        g().texSubImage2D(t, level, x, y, w, h, fmt, type, view, offset);
      },
      glUniform1fv: (l, n, p) => g().uniform1fv(self.locations[l], f32(p, n)),
      glUniform1i: (l, v) => g().uniform1i(self.locations[l], v),
      glUniform1iv: (l, n, p) => g().uniform1iv(self.locations[l], i32(p, n)),
      glUniform2fv: (l, n, p) => g().uniform2fv(self.locations[l], f32(p, 2 * n)),
      glUniform2iv: (l, n, p) => g().uniform2iv(self.locations[l], i32(p, 2 * n)),
      glUniform3fv: (l, n, p) => g().uniform3fv(self.locations[l], f32(p, 3 * n)),
      glUniform3iv: (l, n, p) => g().uniform3iv(self.locations[l], i32(p, 3 * n)),
      glUniform4f: (l, a, b, c, d) => g().uniform4f(self.locations[l], a, b, c, d),
      glUniform4fv: (l, n, p) => g().uniform4fv(self.locations[l], f32(p, 4 * n)),
      glUniform4iv: (l, n, p) => g().uniform4iv(self.locations[l], i32(p, 4 * n)),
      glUniformMatrix4fv: (l, n, transpose, p) => g().uniformMatrix4fv(self.locations[l], !!transpose, f32(p, 16 * n)),
      glUseProgram: (p) => {
        g().useProgram(self.obj(p));
        if (self.deletedProgram && g().getParameter(g().CURRENT_PROGRAM) !== self.obj(self.deletedProgram)) {
          self.forgetUniforms(self.take(self.deletedProgram));
          self.deletedProgram = 0;
        }
      },
      glVertexAttrib1fv: (i, p) => g().vertexAttrib1fv(i, f32(p, 1)),
      glVertexAttrib2fv: (i, p) => g().vertexAttrib2fv(i, f32(p, 2)),
      glVertexAttrib3fv: (i, p) => g().vertexAttrib3fv(i, f32(p, 3)),
      glVertexAttrib4fv: (i, p) => g().vertexAttrib4fv(i, f32(p, 4)),
      glVertexAttribDivisor: (i, d) => g().vertexAttribDivisor(i, d),
      glVertexAttribPointer: (i, size, type, norm, stride, offset) => g().vertexAttribPointer(i, size, type, !!norm, stride, offset),
      glViewport: (x, y, w, h) => g().viewport(x, y, w, h),
    };
  }
}

// -------------------------------------------------------------------------

// The worklet, which is loaded from this text so the page is still one file.
// It plays what it has been sent and asks for a chunk more whenever what it
// holds and what it has asked for fall below its mark. The mark starts at
// two chunks and grows by one each time the sound runs dry, up to sixteen:
// the page answers between two of its own tasks, so what is queued has to
// cover the longest task the page runs, which only the page's own program
// decides. `null` from the page drops everything, which is a stop or a start.
const PULL = `
class Pull extends AudioWorkletProcessor {
  constructor(options) {
    super();
    this.channels = options.processorOptions.channels;
    this.chunk = options.processorOptions.chunk;
    this.mark = 2 * this.chunk;
    this.reset();
    this.port.onmessage = (e) => {
      if (e.data === null) return this.reset();
      const frames = e.data.length / this.channels;
      this.queue.push(e.data);
      this.queued += frames;
      this.asked = Math.max(0, this.asked - frames);
      this.fed = true;
    };
  }
  reset() {
    this.queue = [];
    this.at = 0;
    this.queued = 0;
    this.asked = 0;
    this.fed = false;
    this.dry = false;
  }
  process(inputs, outputs) {
    const out = outputs[0];
    const frames = out[0].length;
    const k = this.channels;
    let i = 0;
    while (i < frames && this.queue.length > 0) {
      const head = this.queue[0];
      const n = Math.min(head.length / k - this.at, frames - i);
      for (let c = 0; c < out.length; c++) {
        const ch = out[c];
        const from = Math.min(c, k - 1);
        for (let f = 0; f < n; f++) ch[i + f] = head[(this.at + f) * k + from];
      }
      i += n;
      this.at += n;
      this.queued -= n;
      if (this.at * k >= head.length) {
        this.queue.shift();
        this.at = 0;
      }
    }
    if (i < frames && this.fed && !this.dry) {
      this.dry = true;
      if (this.mark < 16 * this.chunk) this.mark += this.chunk;
      this.port.postMessage("dry");
    } else if (i === frames) {
      this.dry = false;
    }
    while (this.queued + this.asked < this.mark) {
      this.port.postMessage(this.queued);
      this.asked += this.chunk;
    }
    return true;
  }
}
registerProcessor("tsllvm-pull", Pull);
`;

function proxied(table, missing) {
  return new Proxy(table, { get: (t, k) => (k in t ? t[k] : missing(String(k))) });
}

function argsFromQuery() {
  const out = [];
  for (const [k, v] of new URLSearchParams(location.search)) if (k === "arg") out.push(v);
  return out;
}

// raylib's `MouseCursor` enumeration, in CSS's words.
const CURSORS = ["default", "default", "text", "crosshair", "pointer", "ew-resize", "ns-resize", "nwse-resize", "nesw-resize", "move", "not-allowed"];

// `KeyboardEvent.code` to raylib's `KeyboardKey`, which is GLFW's numbering:
// a letter is its capital, a digit is itself, and the rest are these.
const KEYS = {
  Space: 32, Quote: 39, Comma: 44, Minus: 45, Period: 46, Slash: 47,
  Digit0: 48, Digit1: 49, Digit2: 50, Digit3: 51, Digit4: 52, Digit5: 53, Digit6: 54, Digit7: 55, Digit8: 56, Digit9: 57,
  Semicolon: 59, Equal: 61,
  BracketLeft: 91, Backslash: 92, BracketRight: 93, Backquote: 96,
  Escape: 256, Enter: 257, Tab: 258, Backspace: 259, Insert: 260, Delete: 261,
  ArrowRight: 262, ArrowLeft: 263, ArrowDown: 264, ArrowUp: 265,
  PageUp: 266, PageDown: 267, Home: 268, End: 269,
  CapsLock: 280, ScrollLock: 281, NumLock: 282, PrintScreen: 283, Pause: 284,
  F1: 290, F2: 291, F3: 292, F4: 293, F5: 294, F6: 295, F7: 296, F8: 297, F9: 298, F10: 299, F11: 300, F12: 301,
  ShiftLeft: 340, ControlLeft: 341, AltLeft: 342, MetaLeft: 343,
  ShiftRight: 344, ControlRight: 345, AltRight: 346, MetaRight: 347, ContextMenu: 348,
  Numpad0: 320, Numpad1: 321, Numpad2: 322, Numpad3: 323, Numpad4: 324, Numpad5: 325, Numpad6: 326, Numpad7: 327, Numpad8: 328, Numpad9: 329,
  NumpadDecimal: 330, NumpadDivide: 331, NumpadMultiply: 332, NumpadSubtract: 333, NumpadAdd: 334, NumpadEnter: 335, NumpadEqual: 336,
};
for (let i = 0; i < 26; i++) KEYS["Key" + String.fromCharCode(65 + i)] = 65 + i;

// The keys a page would otherwise act on itself: scrolling, a tab away,
// the browser's own F-key bindings.
const PREVENT = new Set(["Backspace", "Tab", "Insert", "Delete", "Home", "End", "PageUp", "PageDown",
  "ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Space",
  "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12"]);
