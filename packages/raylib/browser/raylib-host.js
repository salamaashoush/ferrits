// Declarative `wasm32-browser` host plugin for `@ferrits/raylib`.
//
// Supplies the `raylib` (canvas, input, gamepads, Web Audio pull worklet) and
// `gl` (WebGL 2 over rlgl) WebAssembly import namespaces on top of `ferrits.js`.

export function register(host) {
  const rl = new RaylibHost(host);
  return {
    modules: {
      raylib: rl.raylibImports(),
      gl: rl.glImports(),
    },
    onFinish: () => rl.finish(),
  };
}

class RaylibHost {
  constructor(host) {
    this.host = host;
    this.gfxOwner = null;
    this.canvas = null;
    this.scale = 1;
    this.logical = { w: 0, h: 0 };
    this.cursorName = "default";
    this.clipboard = "";
    this.gl = null;
    this.objects = [null];
    this.free = [];
    this.locations = [null];
    this.freeLocations = [];
    this.uniformsOf = new Map();
    this.deletedProgram = 0;
    this.audio = null;
  }

  resetCanvasState() {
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

  finish() {
    this.canvasClose();
    this.audioClose();
  }

  raylibImports() {
    const h = this.host;
    const self = this;
    return {
      canvas_init: (width, height, scale) => self.canvasInit(width, height, scale) ? 1 : 0,
      canvas_size: (wp, hp) => {
        const v = h.view();
        v.setInt32(wp, self.canvas ? self.canvas.width : 0, true);
        v.setInt32(hp, self.canvas ? self.canvas.height : 0, true);
      },
      canvas_resize: (width, height, scale) => self.canvasResize(width, height, scale),
      canvas_close: () => self.canvasClose(),
      screen_size: (wp, hp) => {
        const v = h.view();
        v.setInt32(wp, screen.width, true);
        v.setInt32(hp, screen.height, true);
      },
      device_pixel_ratio: () => window.devicePixelRatio || 1,
      set_title: (ptr) => { document.title = h.cstr(ptr); },
      fullscreen: (on) => {
        if (self.gfxOwner) h.canvasMode(self.gfxOwner, "fullscreen", on !== 0).catch(() => {});
      },
      cursor_show: (shown) => {
        if (self.canvas) self.canvas.style.cursor = shown ? self.cursorName : "none";
      },
      cursor_lock: (locked) => {
        if (self.gfxOwner) h.canvasMode(self.gfxOwner, "pointerLock", locked !== 0).catch(() => {});
      },
      cursor_kind: (kind) => {
        self.cursorName = CURSORS[kind] ?? "default";
        if (self.canvas && self.canvas.style.cursor !== "none") self.canvas.style.cursor = self.cursorName;
      },
      open_url: (ptr) => { window.open(h.cstr(ptr), "_blank"); },
      clipboard_set: (ptr) => { navigator.clipboard?.writeText(h.cstr(ptr)).catch(() => {}); },
      clipboard_get: (buf, cap) => h.writeCstr(buf, cap, self.clipboard ?? ""),
      gamepads: (state, pads) => self.gamepads(state, pads),
      gamepad_name: (pad, buf, cap) => h.writeCstr(buf, cap, self.gamepad(pad)?.id ?? ""),
      gamepad_vibrate: (pad, left, right, ms) => {
        const actuator = self.gamepad(pad)?.vibrationActuator;
        actuator?.playEffect?.("dual-rumble", { startDelay: 0, duration: ms, weakMagnitude: left, strongMagnitude: right })?.catch?.(() => {});
      },
      audio_open: (channels, rate, chunk) => self.audioOpen(channels, rate, chunk),
      audio_start: () => self.audioRun(true),
      audio_stop: () => self.audioRun(false),
      audio_close: () => self.audioClose(),
    };
  }

  canvasInit(width, height, scale) {
    if (this.gfxOwner) return false;
    const owner = this.host.openCanvas(width, height, scale, undefined, () => this.resetCanvasState());
    this.gfxOwner = owner;
    this.canvas = owner.canvas;
    this.scale = scale || 1;
    this.logical = { w: width, h: height };
    try {
      this.canvas.tabIndex = 0;
      this.cursorName = "default";
      this.gl = this.host.canvasContext(owner, "webgl2", {
        alpha: false,
        antialias: false,
        depth: true,
        stencil: false,
        premultipliedAlpha: false,
        preserveDrawingBuffer: true,
        powerPreference: "high-performance",
      });
      if (!this.gl) {
        this.host.closeCanvas(owner);
        return false;
      }
      this.listenInput();
      this.canvas.focus();
      return !owner.closed;
    } catch (error) {
      this.host.closeCanvas(owner);
      throw error;
    }
  }

  canvasClose() {
    if (this.gfxOwner) this.host.closeCanvas(this.gfxOwner);
  }

  canvasResize(width, height, scale) {
    if (!this.canvas) return;
    this.scale = scale || 1;
    this.canvasSize(width, height);
  }

  canvasSize(width, height) {
    this.logical = { w: width, h: height };
    this.host.sizeCanvas(this.gfxOwner, width, height, this.scale);
  }

  gamepad(pad) {
    const pads = navigator.getGamepads ? navigator.getGamepads() : [];
    return pads[pad] ?? null;
  }

  gamepads(state, slots) {
    const pads = navigator.getGamepads ? navigator.getGamepads() : [];
    const v = this.host.view();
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

  listenInput() {
    const h = this.host;
    const c = this.canvas;
    const owner = this.gfxOwner;
    const x = h.exports;
    const at = (e) => {
      const r = c.getBoundingClientRect();
      const sx = this.logical.w / r.width;
      const sy = this.logical.h / r.height;
      return [(e.clientX - r.left) * sx, (e.clientY - r.top) * sy];
    };
    const on = (target, name, f, opts) => h.listenOwned(owner, target, name, f, opts);
    on(c, "keydown", (e) => {
      const key = KEYS[e.code] ?? 0;
      if (key) x.ferrits_key(key, 1, e.repeat ? 1 : 0);
      if (e.key.length === 1 && !e.ctrlKey && !e.metaKey) x.ferrits_char(e.key.codePointAt(0));
      if (PREVENT.has(e.code) || e.ctrlKey) e.preventDefault();
    });
    on(c, "keyup", (e) => {
      const key = KEYS[e.code] ?? 0;
      if (key) x.ferrits_key(key, 0, 0);
    });
    on(c, "mousedown", (e) => {
      c.focus();
      if (owner.closed) return;
      const [px, py] = at(e);
      x.ferrits_mouse_move(px, py, e.movementX, e.movementY);
      x.ferrits_mouse_button(e.button, 1);
      e.preventDefault();
    });
    on(window, "mouseup", (e) => { x.ferrits_mouse_button(e.button, 0); });
    on(c, "mousemove", (e) => {
      const [px, py] = at(e);
      x.ferrits_mouse_move(px, py, e.movementX, e.movementY);
    });
    on(c, "wheel", (e) => {
      x.ferrits_wheel(e.deltaX / 100, -e.deltaY / 100);
      e.preventDefault();
    }, { passive: false });
    on(c, "contextmenu", (e) => e.preventDefault());
    const touches = (e, action) => {
      const list = e.touches;
      for (let i = 0; i < list.length && i < 8; i++) {
        const [px, py] = at(list[i]);
        x.ferrits_touch_point(i, list[i].identifier, px, py, 1);
      }
      x.ferrits_touch_count(list.length, action);
      e.preventDefault();
    };
    on(c, "touchstart", (e) => touches(e, 1), { passive: false });
    on(c, "touchmove", (e) => touches(e, 2), { passive: false });
    on(c, "touchend", (e) => touches(e, 0), { passive: false });
    on(c, "touchcancel", (e) => touches(e, 3), { passive: false });
    on(c, "focus", () => x.ferrits_focus(1));
    on(c, "blur", () => x.ferrits_focus(0));
    on(window, "focus", () => x.ferrits_focus(document.activeElement === c ? 1 : 0));
    on(window, "blur", () => x.ferrits_focus(0));
    on(document, "pointerlockchange", () => x.ferrits_pointer_lock(h.ownsCanvasMode(owner, "pointerLockElement") ? 1 : 0));
    on(document, "fullscreenchange", () => {
      const onFs = h.ownsCanvasMode(owner, "fullscreenElement");
      x.ferrits_fullscreen_change(onFs ? 1 : 0);
      if (onFs) {
        this.canvasSize(screen.width, screen.height);
        x.ferrits_resize(screen.width, screen.height);
      }
    });
    on(window, "paste", (e) => { this.clipboard = e.clipboardData?.getData("text") ?? ""; });
    on(c, "dragover", (e) => e.preventDefault());
    on(c, "drop", (e) => {
      e.preventDefault();
      const files = Array.from(e.dataTransfer?.files ?? []);
      if (!files.length) return;
      Promise.all(files.map(async (f) => {
        const bytes = new Uint8Array(await f.arrayBuffer());
        if (!owner.closed && !h.finished) h.putFile(`/drop/${f.name}`, bytes);
        return `/drop/${f.name}`;
      })).then((paths) => {
        h.guard(() => {
          if (owner.closed) return h.turn();
          const bytes = new TextEncoder().encode(paths.join("\0") + "\0");
          const ptr = h.exports.ferrits_drop_room(bytes.length);
          if (ptr === 0) throw new Error("ferrits: no room for the dropped paths");
          new Uint8Array(h.memory.buffer, ptr, bytes.length).set(bytes);
          h.exports.ferrits_drop(paths.length, bytes.length);
          return h.turn();
        });
      }, (error) => {
        h.guard(() => {
          if (!owner.closed) throw error;
          return h.turn();
        });
      });
    });
  }

  audioOpen(channels, rate, chunk) {
    const Context = globalThis.AudioContext ?? globalThis.webkitAudioContext;
    if (!Context || typeof AudioWorkletNode === "undefined") return 0;
    let ctx;
    try {
      ctx = new Context(rate > 0 ? { latencyHint: "interactive", sampleRate: rate } : { latencyHint: "interactive" });
    } catch {
      return 0;
    }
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
      a.node = new AudioWorkletNode(ctx, "ferrits-pull", {
        numberOfInputs: 0,
        numberOfOutputs: 1,
        outputChannelCount: [channels],
        processorOptions: { channels, chunk },
      });
      a.node.port.onmessage = (e) => this.audioPull(a, e.data);
      a.node.connect(ctx.destination);
    }, (e) => console.warn("ferrits: the audio worklet did not load", e));
    const wake = () => {
      if (this.audio === a && a.running) ctx.resume().catch(() => {});
    };
    for (const name of ["pointerdown", "keydown", "touchend"]) window.addEventListener(name, wake, { capture: true });
    ctx.addEventListener("statechange", () => {
      if (ctx.state === "running" || ctx.state === "closed") {
        for (const name of ["pointerdown", "keydown", "touchend"]) window.removeEventListener(name, wake, { capture: true });
      }
    });
    if (this.host.trace === "audio") {
      a.trace = setInterval(() => {
        const ms = (frames) => (1000 * frames / ctx.sampleRate).toFixed(1);
        const line = `audio: ${ctx.state}, ${ctx.sampleRate} Hz, queued ${a.depth} frames (${ms(a.depth)} ms), ` +
          `ran dry ${a.dry} times, ${a.pulls} pulls, context ${(1000 * (ctx.baseLatency ?? 0)).toFixed(1)} ms, ` +
          `output ${(1000 * (ctx.outputLatency ?? 0)).toFixed(1)} ms\n`;
        this.host.write(2, new TextEncoder().encode(line));
      }, 1000);
    }
    return ctx.sampleRate;
  }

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

  audioPull(a, msg) {
    if (msg === "dry") {
      a.dry++;
      return;
    }
    if (this.audio !== a || !a.running) return;
    a.depth = msg;
    a.pulls++;
    let samples = null;
    const h = this.host;
    h.guard(() => {
      const ptr = h.exports.ferrits_audio_pull(a.chunk);
      if (ptr !== 0) samples = new Float32Array(h.memory.buffer, ptr, a.chunk * a.channels).slice();
    });
    if (samples === null) samples = new Float32Array(a.chunk * a.channels);
    a.node.port.postMessage(samples, [samples.buffer]);
  }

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
    const h = this.host;
    const g = () => self.gl;
    const f32 = (ptr, n) => new Float32Array(h.memory.buffer, ptr, n);
    const i32 = (ptr, n) => new Int32Array(h.memory.buffer, ptr, n);
    const u32 = (ptr, n) => new Uint32Array(h.memory.buffer, ptr, n);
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
    const pixels = (type, ptr) => {
      switch (type) {
        case 0x1406: return [new Float32Array(h.memory.buffer), ptr >> 2];
        case 0x140B:
        case 0x8033: case 0x8034: case 0x8363:
        case 0x1403: return [new Uint16Array(h.memory.buffer), ptr >> 1];
        case 0x1405: return [new Uint32Array(h.memory.buffer), ptr >> 2];
        default: return [new Uint8Array(h.memory.buffer), ptr];
      }
    };
    const log = (text, max, lengthPtr, ptr) => {
      const n = max > 0 ? h.writeCstr(ptr, max, text) : 0;
      if (lengthPtr) h.view().setInt32(lengthPtr, n, true);
    };
    return {
      glActiveTexture: (t) => g().activeTexture(t),
      glAttachShader: (p, s) => g().attachShader(self.obj(p), self.obj(s)),
      glBindAttribLocation: (p, i, name) => g().bindAttribLocation(self.obj(p), i, h.cstr(name)),
      glBindBuffer: (t, b) => g().bindBuffer(t, self.obj(b)),
      glBindFramebuffer: (t, b) => g().bindFramebuffer(t, self.obj(b)),
      glBindRenderbuffer: (t, b) => g().bindRenderbuffer(t, self.obj(b)),
      glBindTexture: (t, b) => g().bindTexture(t, self.obj(b)),
      glBindVertexArray: (a) => g().bindVertexArray(self.obj(a)),
      glBlendEquation: (m) => g().blendEquation(m),
      glBlendEquationSeparate: (a, b) => g().blendEquationSeparate(a, b),
      glBlendFunc: (a, b) => g().blendFunc(a, b),
      glBlendFuncSeparate: (a, b, c, d) => g().blendFuncSeparate(a, b, c, d),
      glBlitFramebuffer: (a, b, c, d, e, f, hh, i, mask, filter) => g().blitFramebuffer(a, b, c, d, e, f, hh, i, mask, filter),
      glBufferData: (t, size, data, usage) => {
        if (data === 0) g().bufferData(t, size, usage);
        else g().bufferData(t, h.bytes(), usage, data, size);
      },
      glBufferSubData: (t, offset, size, data) => g().bufferSubData(t, offset, h.bytes(), data, size),
      glCheckFramebufferStatus: (t) => g().checkFramebufferStatus(t),
      glClear: (m) => g().clear(m),
      glClearColor: (r, gg, b, a) => g().clearColor(r, gg, b, a),
      glClearDepthf: (d) => g().clearDepth(d),
      glColorMask: (r, gg, b, a) => g().colorMask(!!r, !!gg, !!b, !!a),
      glCompileShader: (s) => g().compileShader(self.obj(s)),
      glCompressedTexImage2D: (t, level, fmt, w, hh, border, size, data) =>
        g().compressedTexImage2D(t, level, fmt, w, hh, border, h.bytes(), data, size),
      glCreateProgram: () => self.put(g().createProgram()),
      glCreateShader: (t) => self.put(g().createShader(t)),
      glCullFace: (m) => g().cullFace(m),
      glDeleteBuffers: (n, p) => del(n, p, (o) => g().deleteBuffer(o)),
      glDeleteFramebuffers: (n, p) => del(n, p, (o) => g().deleteFramebuffer(o)),
      glDeleteProgram: (p) => {
        const o = self.obj(p);
        if (!o || self.deletedProgram === p) return;
        g().deleteProgram(o);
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
      glGetAttribLocation: (p, name) => g().getAttribLocation(self.obj(p), h.cstr(name)),
      glGetError: () => g().getError(),
      glGetFloatv: (pname, out) => {
        const v = g().getParameter(pname);
        if (typeof v === "number") f32(out, 1)[0] = v;
        else if (v && v.length !== undefined) f32(out, v.length).set(v);
      },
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
        if (pname === 0x8B84) v = (g().getProgramInfoLog(o) ?? "").length + 1;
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
        h.writeCstr(buf, cap, String(text));
      },
      glGetUniformLocation: (p, name) => {
        const o = self.obj(p);
        const key = h.cstr(name);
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
      glReadPixels: (x, y, w, hh, fmt, type, ptr) => {
        const [view, offset] = pixels(type, ptr);
        g().readPixels(x, y, w, hh, fmt, type, view, offset);
      },
      glRenderbufferStorage: (t, fmt, w, hh) => g().renderbufferStorage(t, fmt, w, hh),
      glScissor: (x, y, w, hh) => g().scissor(x, y, w, hh),
      glShaderSource: (s, count, strings, lengths) => {
        const v = h.view();
        let source = "";
        for (let i = 0; i < count; i++) {
          const ptr = v.getUint32(strings + 4 * i, true);
          const len = lengths ? v.getInt32(lengths + 4 * i, true) : -1;
          source += len < 0 ? h.cstr(ptr) : new TextDecoder().decode(h.bytes().subarray(ptr, ptr + len));
        }
        g().shaderSource(self.obj(s), source);
      },
      glTexImage2D: (t, level, internal, w, hh, border, fmt, type, ptr) => {
        if (ptr === 0) g().texImage2D(t, level, internal, w, hh, border, fmt, type, null);
        else {
          const [view, offset] = pixels(type, ptr);
          g().texImage2D(t, level, internal, w, hh, border, fmt, type, view, offset);
        }
      },
      glTexParameterf: (t, pname, v) => g().texParameterf(t, pname, v),
      glTexParameteri: (t, pname, v) => g().texParameteri(t, pname, v),
      glTexSubImage2D: (t, level, x, y, w, hh, fmt, type, ptr) => {
        const [view, offset] = pixels(type, ptr);
        g().texSubImage2D(t, level, x, y, w, hh, fmt, type, view, offset);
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
      glViewport: (x, y, w, hh) => g().viewport(x, y, w, hh),
    };
  }
}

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
registerProcessor("ferrits-pull", Pull);
`;

const CURSORS = ["default", "default", "text", "crosshair", "pointer", "ew-resize", "ns-resize", "nwse-resize", "nesw-resize", "move", "not-allowed"];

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

const PREVENT = new Set(["Backspace", "Tab", "Insert", "Delete", "Home", "End", "PageUp", "PageDown",
  "ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Space",
  "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12"]);
