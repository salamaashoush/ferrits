// ReadableStream<T>, WritableStream<T>, and TransformStream<A, B> over
// arbitrary counted object, class, and union chunk types.

class Packet {
  readonly id: number;
  readonly tag: string;
  constructor(id: number, tag: string) {
    this.id = id;
    this.tag = tag;
  }
}

class Marker {
  readonly code: number;
  constructor(code: number) {
    this.code = code;
  }
}

type Frame = Packet | Marker;

async function main(): Promise<void> {
  // 1. ReadableStream of class instances + getReader()
  const rs = new ReadableStream<Packet>({
    start(c) {
      c.enqueue(new Packet(1, "alpha"));
      c.enqueue(new Packet(2, "beta"));
      c.close();
    },
  });
  const reader = rs.getReader();
  const seen: string[] = [];
  while (true) {
    const step = await reader.read();
    if (step.done) break;
    seen.push(`${step.value.id}:${step.value.tag}`);
  }
  console.log("reader:", seen.join(","));

  // 2. TransformStream<Frame, { label: string }> + WritableStream<{ label: string }> + pipeThrough + pipeTo
  const source = new ReadableStream<Frame>({
    start(c) {
      c.enqueue(new Packet(10, "p1"));
      c.enqueue(new Marker(99));
      c.enqueue(new Packet(20, "p2"));
      c.close();
    },
  });

  const tx = new TransformStream<Frame, { label: string }>({
    transform(chunk, c) {
      if (chunk instanceof Packet) {
        c.enqueue({ label: `P(${chunk.id},${chunk.tag})` });
      } else {
        c.enqueue({ label: `M(${chunk.code})` });
      }
    },
  });

  const out: string[] = [];
  const ws = new WritableStream<{ label: string }>({
    write(item) {
      out.push(item.label);
    },
  });

  await source.pipeThrough(tx).pipeTo(ws);
  console.log("piped:", out.join("|"));

  // 3. tee() + for-await over union chunks
  const src2 = new ReadableStream<Frame>({
    start(c) {
      c.enqueue(new Marker(7));
      c.enqueue(new Packet(8, "z"));
      c.close();
    },
  });
  const [b1, b2] = src2.tee();
  const a1: string[] = [];
  const a2: string[] = [];
  for await (const f of b1) {
    a1.push(f instanceof Packet ? `P${f.id}` : `M${f.code}`);
  }
  for await (const f of b2) {
    a2.push(f instanceof Packet ? `P${f.id}` : `M${f.code}`);
  }
  console.log("tee:", a1.join(","), "/", a2.join(","));
}

await main();
