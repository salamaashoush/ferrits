// Objects that only reach each other die together, whichever of them a
// frame holds. A request and a response that point at each other, with
// listener closures over both stored in their own tables, are a group that
// outlives nothing but the call that built it; the same group with one member
// handed out keeps every member it reaches.
type Listener = (v: number) => void;

class Emitter {
  listeners = new Map<string, Listener[]>();
  on(name: string, f: Listener): this {
    let l = this.listeners.get(name);
    if (!l) {
      l = [];
      this.listeners.set(name, l);
    }
    l.push(f);
    return this;
  }
  emit(name: string, v: number): void {
    const l = this.listeners.get(name);
    if (l) for (const f of l) f(v);
  }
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
  req.on("data", (v) => {
    req.body += v;
  });
  req.on("end", () => {
    res.sent = req.body;
    res.emit("finish", res.sent);
  });
  res.on("finish", (v) => {
    total += v + res.req.id;
  });
  req.emit("data", id & 7);
  req.emit("data", 1);
  req.emit("end", 0);
}
for (let i = 0; i < 1000; i++) handle(i);
console.log("handled:", total);

// One member kept past the call keeps the rest of its group.
const kept: Response[] = [];
function keepOne(id: number): void {
  const req = new Request(id);
  const res = new Response(req);
  req.on("data", (v) => {
    res.sent += v + req.id;
  });
  if (id % 2 === 0) kept.push(res);
  req.emit("data", 1);
}
for (let i = 0; i < 6; i++) keepOne(i);
for (const r of kept) {
  r.req.emit("data", 10);
  console.log("kept:", r.req.id, r.sent);
}

// A listener handed to something outside the group keeps what it captured.
const outside: Listener[] = [];
function leakListener(id: number): void {
  const req = new Request(id);
  const f: Listener = (v) => {
    req.body += v;
    console.log("outside:", req.id, req.body);
  };
  req.on("data", f);
  outside.push(f);
}
leakListener(7);
leakListener(8);
for (const f of outside) f(3);

// A chained `on` answers its receiver, and the answer kept is the group kept.
const chained: Emitter[] = [];
function chain(id: number): void {
  const req = new Request(id);
  chained.push(req.on("data", (v) => console.log("chained:", req.id, v)));
}
chain(1);
chain(2);
for (const e of chained) e.emit("data", 5);

// Objects holding each other with no frame object between them outlive the
// frame, so a root any of them points at cannot be in it: a ring built in a
// loop off a local head, and a constructor that rings its own receiver.
class Ring {
  next: Ring | null = null;
  prev: Ring | null = null;
  id: number;
  constructor(id: number) {
    this.id = id;
  }
}
function ring(n: number): number {
  const head = new Ring(0);
  let tail = head;
  for (let i = 1; i < n; i++) {
    const x = new Ring(i);
    x.prev = tail;
    tail.next = x;
    tail = x;
  }
  return tail.id + (head.next ? head.next.id : 0);
}
console.log("ring:", ring(5), ring(1000));

class Owner {
  part: Part;
  constructor() {
    this.part = new Part(this);
    this.part.twin = new Part(this);
    this.part.twin.twin = this.part;
  }
}
class Part {
  owner: Owner;
  twin: Part | null = null;
  constructor(owner: Owner) {
    this.owner = owner;
  }
}
function owned(): number {
  const o = new Owner();
  return o.part.twin === null ? 0 : o.part.twin.owner === o ? 1 : 2;
}
let owners = 0;
for (let i = 0; i < 100; i++) owners += owned();
console.log("owned:", owners);
