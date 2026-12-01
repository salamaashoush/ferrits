// Server-Sent Events client (`EventSource`), pure TypeScript over `fetch` and
// `ReadableStream`.
//
// Works on both native and browser targets without any C runtime glue.

interface OpenEntry {
  fn: () => void;
  once: boolean;
}

interface MessageEntry {
  fn: (data: string, type: string, lastEventId: string) => void;
  once: boolean;
}

interface ErrorEntry {
  fn: (err: Error) => void;
  once: boolean;
}

function isEventStreamContentType(ct: string | null): boolean {
  if (ct === null) return false;
  const lower = ct.toLowerCase();
  if (!lower.startsWith("text/event-stream")) return false;
  if (lower.length === 17) return true;
  const next = lower.charCodeAt(17);
  return next === 59 || next === 32; // ';' or ' '
}

function parseAsciiDigits(s: string): number {
  if (s.length === 0) return -1;
  let n = 0;
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c < 48 || c > 57) return -1;
    n = n * 10 + (c - 48);
  }
  return n;
}

export class EventSource {
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSED = 2;

  #url: string;
  #state = 0;
  #retryMs = 3000;
  #lastId = "";
  #line = "";
  #data = "";
  #event = "";
  #sawData = false;
  #pendingCr = false;
  #decoder: TextDecoder;
  #reader: ReadableStreamDefaultReader<Uint8Array> | undefined;
  #timer: ReturnType<typeof setTimeout> | undefined;
  #onOpen: OpenEntry[] = [];
  #onMessage: MessageEntry[] = [];
  #onError: ErrorEntry[] = [];

  constructor(url: string) {
    this.#url = url;
    this.#decoder = new TextDecoder("utf-8");
    void this.#connect();
  }

  get url(): string {
    return this.#url;
  }

  get readyState(): number {
    return this.#state;
  }

  get lastEventId(): string {
    return this.#lastId;
  }

  on(event: "open", listener: () => void): this;
  on(event: "message", listener: (data: string, type: string, lastEventId: string) => void): this;
  on(event: "error", listener: (err: Error) => void): this;
  on(event: string, listener: (...args: any[]) => void): this {
    this.#add(event, listener, false);
    return this;
  }

  once(event: "open", listener: () => void): this;
  once(event: "message", listener: (data: string, type: string, lastEventId: string) => void): this;
  once(event: "error", listener: (err: Error) => void): this;
  once(event: string, listener: (...args: any[]) => void): this {
    this.#add(event, listener, true);
    return this;
  }

  off(event: "open", listener: () => void): this;
  off(event: "message", listener: (data: string, type: string, lastEventId: string) => void): this;
  off(event: "error", listener: (err: Error) => void): this;
  off(event: string, listener: (...args: any[]) => void): this {
    this.#remove(event, listener);
    return this;
  }

  addListener(event: "open", listener: () => void): this;
  addListener(event: "message", listener: (data: string, type: string, lastEventId: string) => void): this;
  addListener(event: "error", listener: (err: Error) => void): this;
  addListener(event: string, listener: (...args: any[]) => void): this {
    this.#add(event, listener, false);
    return this;
  }

  removeListener(event: "open", listener: () => void): this;
  removeListener(event: "message", listener: (data: string, type: string, lastEventId: string) => void): this;
  removeListener(event: "error", listener: (err: Error) => void): this;
  removeListener(event: string, listener: (...args: any[]) => void): this {
    this.#remove(event, listener);
    return this;
  }

  #add(event: string, listener: (...args: any[]) => void, once: boolean): void {
    if (this.#state === 2) return;
    if (event === "open") {
      this.#onOpen.push({ fn: listener as () => void, once });
    } else if (event === "message") {
      this.#onMessage.push({
        fn: listener as (data: string, type: string, lastEventId: string) => void,
        once,
      });
    } else if (event === "error") {
      this.#onError.push({ fn: listener as (err: Error) => void, once });
    }
  }

  #remove(event: string, listener: (...args: any[]) => void): void {
    if (event === "open") {
      const idx = this.#onOpen.findIndex((e) => e.fn === listener);
      if (idx >= 0) this.#onOpen.splice(idx, 1);
    } else if (event === "message") {
      const idx = this.#onMessage.findIndex((e) => e.fn === listener);
      if (idx >= 0) this.#onMessage.splice(idx, 1);
    } else if (event === "error") {
      const idx = this.#onError.findIndex((e) => e.fn === listener);
      if (idx >= 0) this.#onError.splice(idx, 1);
    }
  }

  #emitOpen(): void {
    const src = this.#onOpen;
    if (src.length === 0) return;
    const list = src.slice();
    let hasOnce = false;
    for (let i = 0; i < list.length; i++) {
      if (list[i]!.once) {
        hasOnce = true;
        break;
      }
    }
    if (hasOnce) this.#onOpen = src.filter((e) => !e.once);
    for (let i = 0; i < list.length; i++) {
      list[i]!.fn();
      if (this.#state === 2) return;
    }
  }

  #emitMessage(data: string, type: string, id: string): void {
    const src = this.#onMessage;
    if (src.length === 0) return;
    const list = src.slice();
    let hasOnce = false;
    for (let i = 0; i < list.length; i++) {
      if (list[i]!.once) {
        hasOnce = true;
        break;
      }
    }
    if (hasOnce) this.#onMessage = src.filter((e) => !e.once);
    for (let i = 0; i < list.length; i++) {
      list[i]!.fn(data, type, id);
      if (this.#state === 2) return;
    }
  }

  #emitError(why: string): void {
    const src = this.#onError;
    if (src.length === 0) return;
    const list = src.slice();
    let hasOnce = false;
    for (let i = 0; i < list.length; i++) {
      if (list[i]!.once) {
        hasOnce = true;
        break;
      }
    }
    if (hasOnce) this.#onError = src.filter((e) => !e.once);
    const err = new Error(why);
    for (let i = 0; i < list.length; i++) {
      list[i]!.fn(err);
      if (this.#state === 2) return;
    }
  }

  close(): void {
    if (this.#state === 2) return;
    this.#state = 2;
    if (this.#timer !== undefined) {
      clearTimeout(this.#timer);
      this.#timer = undefined;
    }
    const reader = this.#reader;
    this.#reader = undefined;
    if (reader !== undefined) {
      void reader.cancel().catch(() => {});
    }
    // Release listener lists immediately so listeners that captured `this`
    // cannot keep the closed EventSource alive.
    this.#onOpen = [];
    this.#onMessage = [];
    this.#onError = [];
  }

  #dispatchEvent(): void {
    if (!this.#sawData) {
      this.#event = "";
      return;
    }
    let data = this.#data;
    if (data.length > 0 && data.charCodeAt(data.length - 1) === 10) {
      data = data.slice(0, data.length - 1);
    }
    const type = this.#event.length > 0 ? this.#event : "message";
    const id = this.#lastId;
    this.#data = "";
    this.#event = "";
    this.#sawData = false;
    this.#emitMessage(data, type, id);
  }

  #processLine(line: string): void {
    if (line.length === 0) {
      this.#dispatchEvent();
      return;
    }
    if (line.charCodeAt(0) === 58) return; // ':' comment
    const colon = line.indexOf(":");
    const field = colon >= 0 ? line.slice(0, colon) : line;
    let value = colon >= 0 ? line.slice(colon + 1) : "";
    if (value.length > 0 && value.charCodeAt(0) === 32) {
      value = value.slice(1);
    }
    if (field === "data") {
      this.#data += value + "\n";
      this.#sawData = true;
    } else if (field === "event") {
      this.#event = value;
    } else if (field === "id") {
      if (value.indexOf("\0") < 0) {
        this.#lastId = value;
      }
    } else if (field === "retry") {
      const ms = parseAsciiDigits(value);
      if (ms >= 0) this.#retryMs = ms;
    }
  }

  #parseChunk(chunk: Uint8Array): void {
    const text = this.#decoder.decode(chunk, { stream: true });
    const n = text.length;
    let at = 0;
    if (this.#pendingCr) {
      this.#pendingCr = false;
      if (n > 0 && text.charCodeAt(0) === 10) at = 1;
    }
    while (at < n && this.#state !== 2) {
      const start = at;
      while (at < n) {
        const c = text.charCodeAt(at);
        if (c === 10 || c === 13) break;
        at++;
      }
      this.#line += text.slice(start, at);
      if (at === n) return;
      const isCr = text.charCodeAt(at) === 13;
      const line = this.#line;
      this.#line = "";
      this.#processLine(line);
      if (this.#state === 2) return;
      at++;
      if (!isCr) continue;
      if (at === n) {
        this.#pendingCr = true;
        return;
      }
      if (text.charCodeAt(at) === 10) at++;
    }
  }

  #reconnect(why: string): void {
    if (this.#state === 2) return;
    this.#state = 0;
    this.#reader = undefined;
    this.#line = "";
    this.#data = "";
    this.#event = "";
    this.#sawData = false;
    this.#pendingCr = false;
    this.#emitError(why);
    if (this.#state === 2) return;
    this.#timer = setTimeout(() => {
      this.#timer = undefined;
      if (this.#state === 2) return;
      void this.#connect();
    }, this.#retryMs);
  }

  async #connect(): Promise<void> {
    if (this.#state === 2) return;
    const headers = new Headers();
    headers.set("accept", "text/event-stream");
    if (this.#lastId.length > 0) {
      headers.set("last-event-id", this.#lastId);
    }
    let res: Response;
    try {
      res = await fetch(this.#url, { method: "GET", headers });
    } catch {
      this.#reconnect("the event stream could not be reached");
      return;
    }
    if (this.#state === 2) return;
    if (res.status !== 200 || !isEventStreamContentType(res.headers.get("content-type"))) {
      this.close();
      return;
    }
    const body = res.body;
    if (body === null) {
      this.#reconnect("the event stream answered no body");
      return;
    }
    const reader = body.getReader();
    this.#reader = reader;
    this.#state = 1;
    this.#emitOpen();
    if (this.#state === 2) return;

    try {
      for (;;) {
        const step = await reader.read();
        if (this.#state === 2) return;
        if (step.done) {
          this.#reconnect("the event stream ended");
          return;
        }
        if (step.value !== undefined) {
          this.#parseChunk(step.value);
        }
        if (this.#state === 2) return;
      }
    } catch {
      if (this.#state !== 2) {
        this.#reconnect("the connection to the event stream failed");
      }
    }
  }
}
