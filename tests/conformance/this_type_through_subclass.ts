// A method declared to answer `this` answers the class it was called on, so
// a chain started on a subclass reaches the subclass's own members. That is
// node's `server.on("request", f).listen(port)`, with `on` on the base.
class Emitter {
  count = 0;
  on(name: string, fn: (name: string) => void): this {
    this.count++;
    fn(name);
    return this;
  }
}

class Server extends Emitter {
  listen(port: number): this {
    console.log("listen", port, this.count);
    return this;
  }
}

new Server()
  .on("request", (n) => console.log("on", n))
  .on("close", (n) => console.log("on", n))
  .listen(80)
  .on("error", (n) => console.log("on", n));

// The same through a generic method of a generic base.
class Typed<T extends Record<string, unknown[]>> {
  seen: string[] = [];
  once<K extends keyof T & string>(name: K, fn: (...args: T[K]) => void): this {
    this.seen.push(name);
    return this;
  }
}

class Stream extends Typed<{ data: [Uint8Array]; end: [] }> {
  resume(): this {
    console.log("resume", this.seen.join(","));
    return this;
  }
}

const s = new Stream().once("data", (c) => console.log(c.length)).once("end", () => {}).resume();
console.log(s instanceof Stream, s.seen.length);
