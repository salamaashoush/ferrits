// A cycle a million objects long, made and dropped three times. The collector
// walks the whole ring from whichever node it was offered, and a walk that
// recursed once per edge ran off the end of the main thread's stack.
class Link {
  next: Link | null = null;
  prev: Link | null = null;
  id: number;
  constructor(id: number) {
    this.id = id;
  }
}

function ring(n: number): number {
  const head = new Link(0);
  let tail = head;
  for (let i = 1; i < n; i++) {
    const x = new Link(i);
    x.prev = tail;
    tail.next = x;
    tail = x;
  }
  tail.next = head;
  head.prev = tail;
  return tail.id + head.prev.id;
}

let total = 0;
for (let r = 0; r < 3; r++) total += ring(1_000_000);
console.log(total);
