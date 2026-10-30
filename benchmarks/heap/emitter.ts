// A request and a response per call, each an emitter whose listeners are
// closures over both: the graph a server builds and drops once per request,
// in plain TypeScript.

type Listener = (v: number) => void;
class Emitter {
  listeners = new Map<string, Listener[]>();
  on(name: string, f: Listener): this { let l = this.listeners.get(name); if (!l) { l = []; this.listeners.set(name, l); } l.push(f); return this; }
  emit(name: string, v: number): void { const l = this.listeners.get(name); if (l) for (const f of l) f(v); }
}
class Request extends Emitter {
  body = 0;
  id: number;
  constructor(id: number) {
    super();
    this.id = id;
  }
}
class Response extends Emitter {
  sent = 0;
  req: Request;
  constructor(req: Request) {
    super();
    this.req = req;
  }
}
let total = 0;
function handle(id: number): void {
  const req = new Request(id);
  const res = new Response(req);
  req.on("data", (v) => { req.body += v; });
  req.on("end", () => { res.sent = req.body; res.emit("finish", res.sent); });
  res.on("finish", (v) => { total += v + res.req.id; });
  req.emit("data", id & 7); req.emit("data", 1); req.emit("end", 0);
}
for (let i = 0; i < 1000000; i++) handle(i);
console.log(total);
