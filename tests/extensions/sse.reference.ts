// engines-only: the same conversation as `sse.ts`, with both halves written
// out.
//
// No engine has either of them. Node has no server side of `text/event-stream`
// at all, and its `EventSource` is behind `--experimental-eventsource` in node
// 26, which `just conformance` has no way to pass for one file; bun 1.4 has no
// `EventSource` at any flag. So the framing is written out here on the server
// and read back by hand on the client, over `fetch` and the reader its body
// answers, which node and bun both have.
//
// The client is the format's own state machine and nothing more: a line ends
// at CR, LF or CRLF, one space after the colon is framing rather than value, a
// blank line dispatches, a dispatch with no data is not an event, the last id
// outlives the connection, and `retry` decides how long the wait is.
import http from "node:http";

function say(s: string): void {
  console.log(s);
}

// The framing, which is the whole of what a server has to get right. A newline
// inside a value starts a second line under the same field name.
function field(name: string, value: string): string {
  let out = "";
  for (const line of value.split("\n")) {
    out += name + ": " + (line.endsWith("\r") ? line.slice(0, -1) : line) + "\n";
  }
  return out;
}

let round = 0;
const server = http.createServer((req, res) => {
  round++;
  const resumed = req.headers["last-event-id"];
  res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
  if (round === 1) {
    res.write("retry: 50\n\n");
    res.write(field("data", "plain") + "\n");
    res.write(field("event", "tick") + field("id", "7") + field("data", "one\ntwo") + "\n");
    res.write(field("", "a keep-alive, which dispatches nothing") + "\n");
  } else {
    const after = typeof resumed === "string" ? resumed : "nothing";
    res.write(field("event", "tick") + field("id", "8") + field("data", "resumed after " + after) + "\n");
  }
  res.end();
});

// The client, which is `fetch` with the right `Accept`, the parser above run
// backwards, and a reconnect carrying what it last saw.
class Source {
  url: string;
  readyState = 0;
  lastEventId = "";
  retry = 3000;
  closed = false;
  private data = "";
  private event = "";
  private sawData = false;
  private line = "";
  private pendingCr = false;
  onopen: (() => void) | null = null;
  onmessage: ((data: string, type: string, id: string) => void) | null = null;
  onerror: (() => void) | null = null;

  constructor(url: string) {
    this.url = url;
    void this.run();
  }

  close(): void {
    this.closed = true;
    this.readyState = 2;
  }

  private dispatch(): void {
    if (!this.sawData) {
      this.event = "";
      return;
    }
    const body = this.data.endsWith("\n") ? this.data.slice(0, -1) : this.data;
    const type = this.event === "" ? "message" : this.event;
    this.data = "";
    this.event = "";
    this.sawData = false;
    this.onmessage?.(body, type, this.lastEventId);
  }

  private takeLine(l: string): void {
    if (l === "") {
      this.dispatch();
      return;
    }
    if (l.startsWith(":")) {
      return;
    }
    const at = l.indexOf(":");
    const name = at < 0 ? l : l.slice(0, at);
    let value = at < 0 ? "" : l.slice(at + 1);
    if (value.startsWith(" ")) {
      value = value.slice(1);
    }
    if (name === "data") {
      this.data += value + "\n";
      this.sawData = true;
    } else if (name === "event") {
      this.event = value;
    } else if (name === "id") {
      if (!value.includes("\0")) {
        this.lastEventId = value;
      }
    } else if (name === "retry" && value.length > 0 && /^[0-9]+$/.test(value)) {
      this.retry = Number(value);
    }
  }

  private feed(text: string): void {
    let at = 0;
    if (this.pendingCr) {
      this.pendingCr = false;
      if (text.startsWith("\n")) {
        at = 1;
      }
    }
    while (at < text.length) {
      const start = at;
      while (at < text.length && text[at] !== "\n" && text[at] !== "\r") {
        at++;
      }
      this.line += text.slice(start, at);
      if (at === text.length) {
        return;
      }
      const cr = text[at] === "\r";
      this.takeLine(this.line);
      this.line = "";
      at++;
      if (!cr) {
        continue;
      }
      if (at === text.length) {
        this.pendingCr = true;
        return;
      }
      if (text[at] === "\n") {
        at++;
      }
    }
  }

  private async run(): Promise<void> {
    const dec = new TextDecoder();
    for (;;) {
      if (this.closed) {
        return;
      }
      const headers: Record<string, string> = { accept: "text/event-stream" };
      if (this.lastEventId !== "") {
        headers["last-event-id"] = this.lastEventId;
      }
      let ok = false;
      try {
        const res = await fetch(this.url, { headers });
        const kind = res.headers.get("content-type") ?? "";
        if (res.status === 200 && kind.startsWith("text/event-stream") && res.body !== null) {
          ok = true;
          this.readyState = 1;
          this.onopen?.();
          const reader = res.body.getReader();
          for (;;) {
            const step = await reader.read();
            if (step.done === true || this.closed) {
              break;
            }
            this.feed(dec.decode(step.value));
          }
        }
      } catch {
        ok = false;
      }
      if (this.closed) {
        return;
      }
      if (!ok) {
        // The format's own rule: an answer that is not an event stream fails
        // for good rather than being retried into the same wrong answer.
        this.readyState = 2;
        this.closed = true;
        this.onerror?.();
        return;
      }
      this.readyState = 0;
      this.onerror?.();
      if (this.closed) {
        return;
      }
      await new Promise((r) => setTimeout(r, this.retry));
    }
  }
}

server.on("listening", () => {
  const addr = server.address();
  const port = addr === null || typeof addr === "string" ? 0 : addr.port;
  const es = new Source("http://127.0.0.1:" + String(port) + "/events");
  say("state " + String(es.readyState));

  let seen = 0;
  es.onopen = (): void => {
    say("open " + String(es.readyState));
  };
  es.onmessage = (data: string, type: string, id: string): void => {
    say("message " + JSON.stringify(data) + " type=" + type + " id=" + JSON.stringify(id));
    seen++;
    if (seen === 3) {
      es.close();
      say("closed " + String(es.readyState));
      server.close();
    }
  };
  es.onerror = (): void => {
    say("dropped, state " + String(es.readyState) + " lastEventId " + JSON.stringify(es.lastEventId));
  };
});

server.listen(0, "127.0.0.1");
export {};
