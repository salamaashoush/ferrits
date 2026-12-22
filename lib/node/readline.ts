// `node:readline` overlay: exposes `promises` namespace (`Readline`)
// and `emitKeypressEvents` beside the native `readline` table.

import { EventEmitter } from "./events.ts";
import { Readline } from "./readline/promises.ts";

export const promises = {
  Readline,
};

export interface Key {
  sequence?: string;
  name?: string;
  ctrl?: boolean;
  meta?: boolean;
  shift?: boolean;
  code?: string;
}

export interface KeypressOptions {
  escapeCodeTimeout?: number;
}

const ESC = "\x1b";
const DEFAULT_ESCAPE_CODE_TIMEOUT = 500;
const attachedStreams = new WeakSet<EventEmitter>();
let stdinAttached = false;

function isEscapeCodeName(code: string): string | undefined {
  switch (code) {
    // xterm/gnome ESC O letter
    case "OP": return "f1";
    case "OQ": return "f2";
    case "OR": return "f3";
    case "OS": return "f4";
    // xterm/rxvt ESC [ number ~
    case "[11~": return "f1";
    case "[12~": return "f2";
    case "[13~": return "f3";
    case "[14~": return "f4";
    // from Cygwin and used in libuv
    case "[[A": return "f1";
    case "[[B": return "f2";
    case "[[C": return "f3";
    case "[[D": return "f4";
    case "[[E": return "f5";
    // common
    case "[15~": return "f5";
    case "[17~": return "f6";
    case "[18~": return "f7";
    case "[19~": return "f8";
    case "[20~": return "f9";
    case "[21~": return "f10";
    case "[23~": return "f11";
    case "[24~": return "f12";
    // xterm ESC [ letter
    case "[A": return "up";
    case "[B": return "down";
    case "[C": return "right";
    case "[D": return "left";
    case "[E": return "clear";
    case "[F": return "end";
    case "[H": return "home";
    // xterm/gnome ESC O letter
    case "OA": return "up";
    case "OB": return "down";
    case "OC": return "right";
    case "OD": return "left";
    case "OE": return "clear";
    case "OF": return "end";
    case "OH": return "home";
    // xterm/rxvt ESC [ number ~
    case "[1~": return "home";
    case "[2~": return "insert";
    case "[3~": return "delete";
    case "[4~": return "end";
    case "[5~": return "pageup";
    case "[6~": return "pagedown";
    // putty
    case "[[5~": return "pageup";
    case "[[6~": return "pagedown";
    // rxvt
    case "[7~": return "home";
    case "[8~": return "end";
    // rxvt keys with modifiers
    case "[a": return "up";
    case "[b": return "down";
    case "[c": return "right";
    case "[d": return "left";
    case "[e": return "clear";
    case "[2$": return "insert";
    case "[3$": return "delete";
    case "[5$": return "pageup";
    case "[6$": return "pagedown";
    case "[7$": return "home";
    case "[8$": return "end";
    case "Oa": return "up";
    case "Ob": return "down";
    case "Oc": return "right";
    case "Od": return "left";
    case "Oe": return "clear";
    case "[2^": return "insert";
    case "[3^": return "delete";
    case "[5^": return "pageup";
    case "[6^": return "pagedown";
    case "[7^": return "home";
    case "[8^": return "end";
    // misc
    case "[Z": return "tab";
    default: return undefined;
  }
}

function isShiftKeyCode(code: string): boolean {
  return (
    code === "[a" || code === "[b" || code === "[c" || code === "[d" || code === "[e" ||
    code === "[2$" || code === "[3$" || code === "[5$" || code === "[6$" || code === "[7$" || code === "[8$" ||
    code === "[Z"
  );
}

function isCtrlKeyCode(code: string): boolean {
  return (
    code === "Oa" || code === "Ob" || code === "Oc" || code === "Od" || code === "Oe" ||
    code === "[2^" || code === "[3^" || code === "[5^" || code === "[6^" || code === "[7^" || code === "[8^"
  );
}

function isDigit(code: number): boolean {
  return code >= 48 && code <= 57;
}

function isUpperAscii(code: number): boolean {
  return code >= 65 && code <= 90;
}

function isLowerAscii(code: number): boolean {
  return code >= 97 && code <= 122;
}

function parseEscapeSequence(seq: string, escaped: boolean): Key {
  const key: Key = {
    sequence: seq,
    name: undefined,
    ctrl: false,
    meta: escaped,
    shift: false,
  };

  // Strip leading ESC (and double-ESC prefix if escaped)
  let body = seq;
  if (body.startsWith(ESC + ESC)) {
    key.meta = true;
    body = body.slice(2);
  } else if (body.startsWith(ESC)) {
    body = body.slice(1);
  }

  // Parse CSI / SS3 sequence:
  // Forms:
  //   [A, [1;2A, [3;5~, [15~, [[A, [2$, [3^, [a, [Z
  //   OA, OP, O2P, O1;5P, Oa
  let cmd = "";
  let modifier = 1;

  if (body.startsWith("[[") && body.length === 3) {
    cmd = body;
  } else if (body.startsWith("[") || body.startsWith("O")) {
    const lead = body[0]!;
    const rest = body.slice(1);
    const last = rest.length > 0 ? rest[rest.length - 1]! : "";
    const middle = rest.length > 0 ? rest.slice(0, rest.length - 1) : "";

    if (middle.length === 0) {
      cmd = lead + last;
    } else if (middle.includes(";")) {
      const parts = middle.split(";");
      const firstPart = parts[0]!;
      const modPart = parts[1]!;
      const parsedMod = Number(modPart);
      if (Number.isInteger(parsedMod) && parsedMod >= 1) {
        modifier = parsedMod;
      }
      if (last === "~" || last === "$" || last === "^") {
        cmd = lead + firstPart + last;
      } else {
        cmd = lead + last;
      }
    } else if (lead === "O") {
      // e.g. O2P -> modifier 2, cmd OP
      const parsedMod = Number(middle);
      if (Number.isInteger(parsedMod) && parsedMod >= 1) {
        modifier = parsedMod;
      }
      cmd = lead + last;
    } else {
      // e.g. [15~, [1~, [2$, [3^
      cmd = lead + middle + last;
    }
  } else {
    // Unknown escape sequence
    key.name = "undefined";
    return key;
  }

  const modBits = modifier - 1;
  key.ctrl = (modBits & 4) !== 0;
  key.meta = key.meta || (modBits & 10) !== 0;
  key.shift = (modBits & 1) !== 0;
  key.code = cmd;

  const mapped = isEscapeCodeName(cmd);
  if (mapped !== undefined) {
    key.name = mapped;
    if (isShiftKeyCode(cmd)) key.shift = true;
    if (isCtrlKeyCode(cmd)) key.ctrl = true;
  } else {
    key.name = "undefined";
  }

  return key;
}

function buildMetaCharKey(seq: string, ch: string): Key {
  const code = ch.charCodeAt(0);
  const key: Key = {
    sequence: seq,
    name: undefined,
    ctrl: false,
    meta: true,
    shift: false,
  };

  if (ch === "\r") {
    key.name = "return";
  } else if (ch === "\n") {
    key.name = "enter";
  } else if (ch === "\t") {
    key.name = "tab";
  } else if (ch === "\b" || ch === "\x7f") {
    key.name = "backspace";
  } else if (ch === " ") {
    key.name = "space";
  } else if (ch === ESC) {
    key.name = "escape";
  } else if (isLowerAscii(code) || isDigit(code)) {
    key.name = ch;
  } else if (isUpperAscii(code)) {
    key.name = ch.toLowerCase();
    key.shift = true;
  }
  return key;
}

function buildCharKey(ch: string): Key {
  const code = ch.charCodeAt(0);
  const key: Key = {
    sequence: ch,
    name: undefined,
    ctrl: false,
    meta: false,
    shift: false,
  };

  if (ch === "\r") {
    key.name = "return";
  } else if (ch === "\n") {
    key.name = "enter";
  } else if (ch === "\t") {
    key.name = "tab";
  } else if (ch === "\b" || ch === "\x7f") {
    key.name = "backspace";
  } else if (ch === " ") {
    key.name = "space";
  } else if (code === 0) {
    key.name = "`";
    key.ctrl = true;
  } else if (code <= 26) {
    // Ctrl+A .. Ctrl+Z
    key.name = String.fromCharCode(code + 96);
    key.ctrl = true;
  } else if (ch.length === 1 && (isLowerAscii(code) || isDigit(code))) {
    key.name = ch;
  } else if (ch.length === 1 && isUpperAscii(code)) {
    key.name = ch.toLowerCase();
    key.shift = true;
  }
  return key;
}

/**
 * Causes the given `EventEmitter` / `Readable` stream to begin emitting
 * `'keypress'` events corresponding to received input.
 *
 * Calling `emitKeypressEvents` multiple times on the same stream is safe
 * and idempotent.
 */
export function emitKeypressEvents(stream: unknown, iface?: KeypressOptions): void {
  if (stream === null || stream === undefined || typeof stream !== "object") {
    throw new TypeError("stream.listenerCount is not a function");
  }
  if (!(stream instanceof EventEmitter)) {
    if (stream === process.stdin) {
      if (stdinAttached) return;
      stdinAttached = true;
      return;
    }
    throw new TypeError("stream.listenerCount is not a function");
  }
  const emitter = stream;
  if (attachedStreams.has(emitter)) return;
  attachedStreams.add(emitter);

  const timeoutMs =
    iface !== undefined && iface.escapeCodeTimeout !== undefined
      ? iface.escapeCodeTimeout
      : DEFAULT_ESCAPE_CODE_TIMEOUT;

  const decoder = new TextDecoder("utf-8");

  // State machine:
  // 0 = NORMAL
  // 1 = ESC (seen one or more leading ESCs)
  // 2 = CSI (seen ESC [)
  // 3 = CSI_DOUBLE (seen ESC [ [)
  // 4 = SS3 (seen ESC O)
  let state = 0;
  let buf = "";
  let escaped = false;
  let pendingHighSurrogate = "";
  let timer: ReturnType<typeof setTimeout> | null = null;

  function clearEscapeTimer(): void {
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
  }

  function emitKey(ch: string | undefined, key: Key): void {
    emitter.emit("keypress", ch, key);
  }

  function flushPendingEscape(): void {
    clearEscapeTimer();
    if (state === 0) return;
    const seq = buf;
    const wasEscaped = escaped;
    state = 0;
    buf = "";
    escaped = false;

    if (seq === ESC || (seq.length >= 2 && seq[0] === ESC && seq[seq.length - 1] === ESC)) {
      emitKey(undefined, {
        sequence: seq,
        name: "escape",
        ctrl: false,
        meta: true,
        shift: false,
      });
    } else if (seq.length === 2 && seq[0] === ESC) {
      emitKey(undefined, buildMetaCharKey(seq, seq[1]!));
    } else {
      emitKey(undefined, parseEscapeSequence(seq, wasEscaped));
    }
  }

  function scheduleEscapeTimer(): void {
    clearEscapeTimer();
    timer = setTimeout(() => {
      timer = null;
      flushPendingEscape();
    }, timeoutMs);
  }

  function feedChar(ch: string): void {
    const code = ch.charCodeAt(0);

    // Combine UTF-16 surrogate pairs for astral code points (e.g. emoji).
    if (pendingHighSurrogate.length > 0) {
      const high = pendingHighSurrogate;
      pendingHighSurrogate = "";
      if (code >= 0xdc00 && code <= 0xdfff) {
        emitKey(high + ch, buildCharKey(high + ch));
        return;
      }
      emitKey(high, buildCharKey(high));
    }

    if (state === 0) {
      if (ch === ESC) {
        state = 1;
        buf = ESC;
        escaped = false;
        scheduleEscapeTimer();
        return;
      }
      if (code >= 0xd800 && code <= 0xdbff) {
        pendingHighSurrogate = ch;
        return;
      }
      emitKey(ch, buildCharKey(ch));
      return;
    }

    if (state === 1) {
      // Seen ESC (or ESC ESC)
      if (ch === ESC) {
        buf += ESC;
        escaped = true;
        scheduleEscapeTimer();
        return;
      }
      if (ch === "[") {
        buf += "[";
        state = 2;
        scheduleEscapeTimer();
        return;
      }
      if (ch === "O") {
        buf += "O";
        state = 4;
        scheduleEscapeTimer();
        return;
      }
      clearEscapeTimer();
      const seq = buf + ch;
      state = 0;
      buf = "";
      escaped = false;
      emitKey(undefined, buildMetaCharKey(seq, ch));
      return;
    }

    if (state === 2) {
      // CSI: ESC [ ...
      if (buf.endsWith("[") && ch === "[") {
        buf += "[";
        state = 3;
        scheduleEscapeTimer();
        return;
      }
      if (isDigit(code) || ch === ";") {
        buf += ch;
        scheduleEscapeTimer();
        return;
      }
      clearEscapeTimer();
      const seq = buf + ch;
      const wasEscaped = escaped;
      state = 0;
      buf = "";
      escaped = false;
      emitKey(undefined, parseEscapeSequence(seq, wasEscaped));
      return;
    }

    if (state === 3) {
      // Linux console ESC [ [ X
      clearEscapeTimer();
      const seq = buf + ch;
      const wasEscaped = escaped;
      state = 0;
      buf = "";
      escaped = false;
      emitKey(undefined, parseEscapeSequence(seq, wasEscaped));
      return;
    }

    // state === 4: SS3 (ESC O ...)
    if (isDigit(code) || ch === ";") {
      buf += ch;
      scheduleEscapeTimer();
      return;
    }
    clearEscapeTimer();
    const seq = buf + ch;
    const wasEscaped = escaped;
    state = 0;
    buf = "";
    escaped = false;
    emitKey(undefined, parseEscapeSequence(seq, wasEscaped));
  }

  function feedString(s: string): void {
    for (let i = 0; i < s.length; i++) {
      feedChar(s[i]!);
    }
  }

  emitter.on("data", (chunk: unknown) => {
    if (typeof chunk === "string") {
      if (chunk.length === 0) {
        flushPendingEscape();
      } else {
        feedString(chunk);
      }
    } else if (chunk instanceof Uint8Array) {
      const text = decoder.decode(chunk, { stream: true });
      if (text.length > 0) {
        feedString(text);
      }
    }
  });

  emitter.on("end", () => {
    const tail = decoder.decode();
    if (tail.length > 0) {
      feedString(tail);
    }
    if (pendingHighSurrogate.length > 0) {
      const high = pendingHighSurrogate;
      pendingHighSurrogate = "";
      emitKey(high, buildCharKey(high));
    }
    flushPendingEscape();
  });

  emitter.on("close", () => {
    clearEscapeTimer();
  });
}
