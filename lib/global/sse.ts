// Server-Sent Events writer (`ServerSentEvents`).
//
// Kept in its own global file (separate from `lib/global/eventsource.ts`) so a
// server that writes `text/event-stream` never references `fetch` or links the
// TLS client stack.

const encoder = new TextEncoder();

interface SseState {
  closed: boolean;
}

function appendField(out: string[], name: string, value: string): void {
  let at = 0;
  const n = value.length;
  for (;;) {
    const nl = value.indexOf("\n", at);
    let end = nl >= 0 ? nl : n;
    if (end > at && value.charCodeAt(end - 1) === 13) {
      end--;
    }
    const line = value.slice(at, end);
    out.push(name + ": " + line + "\n");
    if (nl < 0) return;
    at = nl + 1;
  }
}

export class ServerSentEvents {
  #state: SseState;
  #body: ReadableStream<Uint8Array>;
  #controller: ReadableStreamDefaultController<Uint8Array> | undefined;

  constructor() {
    const state: SseState = { closed: false };
    this.#state = state;
    let ctrl: ReadableStreamDefaultController<Uint8Array> | undefined;
    this.#body = new ReadableStream<Uint8Array>({
      start(controller) {
        ctrl = controller;
      },
      cancel() {
        state.closed = true;
      },
    });
    this.#controller = ctrl;
  }

  #push(text: string): void {
    if (this.#state.closed || this.#controller === undefined || text.length === 0) {
      return;
    }
    this.#controller.enqueue(encoder.encode(text));
  }

  send(data: string, event?: string, id?: string): void {
    if (this.#state.closed) return;
    const parts: string[] = [];
    if (event !== undefined && event.length > 0) {
      appendField(parts, "event", event);
    }
    if (id !== undefined && id.length > 0) {
      appendField(parts, "id", id);
    }
    appendField(parts, "data", data ?? "");
    parts.push("\n");
    this.#push(parts.join(""));
  }

  retry(ms: number): void {
    if (this.#state.closed || !(ms >= 0)) return;
    this.#push("retry: " + String(Math.trunc(ms)) + "\n\n");
  }

  comment(text: string): void {
    if (this.#state.closed) return;
    const parts: string[] = [];
    appendField(parts, "", text ?? "");
    parts.push("\n");
    this.#push(parts.join(""));
  }

  close(): void {
    if (this.#state.closed) return;
    this.#state.closed = true;
    const ctrl = this.#controller;
    this.#controller = undefined;
    if (ctrl !== undefined) {
      try {
        ctrl.close();
      } catch {
        // Already closed or cancelled by consumer.
      }
    }
  }

  get bufferedAmount(): number {
    if (this.#state.closed || this.#controller === undefined) return 0;
    const desired = this.#controller.desiredSize;
    if (desired === null) return 0;
    const queued = 1 - desired;
    return queued > 0 ? queued : 0;
  }

  get body(): ReadableStream<Uint8Array> {
    return this.#body;
  }

  response(): Response {
    const headers = new Headers();
    headers.set("content-type", "text/event-stream");
    headers.set("cache-control", "no-cache");
    return new Response(this.#body, { headers });
  }
}
