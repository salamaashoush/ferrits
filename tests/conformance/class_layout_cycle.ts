// A generic class holding an object layout that holds the class back, at
// two related sets of arguments: whether the two instances share a layout is decided
// over the cycle once, the class pairs and the layout pairs assumed together.
type Callback = (err?: Error | null) => void;

interface Pending<W> {
  count: number;
  cb: Callback;
  state: State<W>;
}

class State<W> {
  pending: Pending<W> | null = null;
  chunks: W[] = [];
  write(chunk: W, cb: Callback): void {
    this.chunks.push(chunk);
    if (this.pending !== null && this.pending.cb === cb) this.pending.count++;
    else this.pending = { count: 1, cb, state: this };
  }
  flush(): number {
    const p = this.pending;
    if (p === null) return 0;
    this.pending = null;
    for (let i = 0; i < p.count; i++) p.cb(null);
    return p.count;
  }
}

let called = 0;
const cb: Callback = () => { called++; };
const a = new State<number>();
a.write(1, cb);
a.write(2, cb);
const b = new State<unknown>();
b.write("x", cb);
console.log(a.flush(), b.flush(), called, a.chunks, b.chunks, a.pending, b.pending);
