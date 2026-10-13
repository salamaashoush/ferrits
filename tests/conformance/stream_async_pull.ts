// A source whose `pull` is asynchronous, which is what a stream over anything
// that has to be waited for looks like: another stream, an async iterator, a
// query that answers a page at a time.
//
// The Streams Standard says a `pull` may answer a promise and what the stream
// does with it. It is not asked again until that promise has fulfilled, so one
// pull is in flight at a time however many reads are waiting; whatever asked
// in the meantime is one more pull, made when this one is over; and a promise
// that rejects fails the stream with what it rejected with, the value itself.
// `start` is the same rule one step earlier: nothing is pulled until its
// promise has fulfilled, and one that rejects fails the stream.
//
// The source is asked a chunk ahead of its consumer. A stream holds its mark
// in chunks, one by default, and pulls while it has room, so a consumer that
// took three chunks has had four pulled for it. That is observable, and the
// counts below are node's.

// One turn of the event loop, by which every promise reaction already queued
// has run. The lines below are printed across these rather than across
// counted microtasks, so what they pin is the order the standard gives and
// not how many ticks a reaction takes.
function turn(): Promise<void> {
  return new Promise<void>((resolve) => setTimeout(resolve, 0));
}

async function rejection(p: Promise<unknown>): Promise<unknown> {
  try {
    await p;
  } catch (e) {
    return e;
  }
  return "it resolved";
}

// --------------------------------------------- a stream over an async source

async function* parts(): AsyncGenerator<Uint8Array<ArrayBuffer>> {
  const encoder = new TextEncoder();
  for (let i = 1; i <= 3; i++) {
    await turn();
    yield encoder.encode("part " + i + ";");
  }
}

function relay(source: AsyncGenerator<Uint8Array<ArrayBuffer>>): ReadableStream<Uint8Array<ArrayBuffer>> {
  return new ReadableStream<Uint8Array<ArrayBuffer>>({
    async pull(controller) {
      const step = await source.next();
      if (step.done) controller.close();
      else controller.enqueue(step.value);
    },
  });
}

async function relayed(): Promise<void> {
  const decoder = new TextDecoder();
  let seen = "";
  for await (const chunk of relay(parts())) seen += "[" + decoder.decode(chunk) + "]";
  console.log("looped:", seen);
  // The same stream as a body, read to its end while it is still being made.
  console.log("as a body:", await new Response(relay(parts())).text());
}

// ------------------------------------------------------- one pull at a time

async function paced(): Promise<void> {
  // Each pull waits here until the test lets it go, which is a slow source
  // with the slowness written down.
  const gates: (() => void)[] = [];
  const open = (): void => {
    const next = gates.shift();
    if (next !== undefined) next();
  };
  let pulls = 0;
  const s = new ReadableStream<string>({
    async pull(c) {
      const id = ++pulls;
      console.log("  pull " + id + " starts with room for " + c.desiredSize);
      await new Promise<void>((resolve) => gates.push(resolve));
      c.enqueue("chunk " + id);
      console.log("  pull " + id + " is over");
    },
  });
  // Nothing is pulled inside the constructor: a stream starts a turn later,
  // and then pulls because it has room, whether or not anything is reading.
  console.log("built, pulled", pulls);
  await turn();
  console.log("a turn later, pulled", pulls);

  const reader = s.getReader();
  const answered: string[] = [];
  const reads: Promise<void>[] = [];
  for (const name of ["a", "b", "c"]) {
    reads.push(reader.read().then((step) => {
      answered.push(name + "=" + step.value);
    }));
  }
  // Three reads are waiting and the source has still been asked once.
  await turn();
  console.log("three reads waiting, pulled", pulls, "answered", answered.length);

  open();
  await turn();
  console.log("first pull let go, pulled", pulls, "answered", answered.join(" "));
  open();
  await turn();
  console.log("second pull let go, pulled", pulls, "answered", answered.join(" "));
  open();
  await Promise.all(reads);
  await turn();
  // Every read has its chunk, in the order it asked, and the source has been
  // asked for a fourth because the stream has room for one.
  console.log("third pull let go, pulled", pulls, "answered", answered.join(" "));
  open();
  await turn();
  // The fourth is in the queue and nobody is waiting, so that is where it
  // stops: a stream at its mark asks for nothing.
  console.log("fourth pull let go, pulled", pulls);
  const fourth = await reader.read();
  await turn();
  console.log("took", fourth.value + ", pulled", pulls);

  // Giving up while a pull is in flight. What that pull goes on to enqueue is
  // refused, and the refusal is the source's own business: it reaches nobody.
  await reader.cancel();
  open();
  await turn();
  const after = await reader.read();
  console.log("cancelled, pulled", pulls, "next read done:", after.done);
}

// ------------------------------------------------ a pull that answers no more

async function failing(): Promise<void> {
  const boom = new RangeError("the source broke");
  let pulls = 0;
  const s = new ReadableStream<string>({
    async pull(c) {
      pulls++;
      await turn();
      if (pulls === 2) throw boom;
      c.enqueue("ok " + pulls);
    },
  });
  const reader = s.getReader();
  const first = await reader.read();
  console.log("before it broke:", first.value);
  // Two reads waiting on the pull that rejects, and both are told the same
  // thing: the value the pull threw.
  const second = rejection(reader.read());
  const third = rejection(reader.read());
  console.log("waiting read:", (await second) === boom, "read behind it:", (await third) === boom);
  console.log("later read:", (await rejection(reader.read())) === boom, "closed:", (await rejection(reader.closed)) === boom);
  await turn();
  console.log("pulled", pulls, "and not again");

  // The same from a loop and from a body, which are the two places a program
  // usually finds out.
  let at = 0;
  const partway = (): ReadableStream<Uint8Array<ArrayBuffer>> =>
    new ReadableStream<Uint8Array<ArrayBuffer>>({
      async pull(c) {
        await turn();
        at++;
        if (at % 3 === 0) throw boom;
        c.enqueue(new Uint8Array([at]));
      },
    });
  const seen: number[] = [];
  try {
    for await (const chunk of partway()) seen.push(chunk[0] ?? -1);
    console.log("loop: unreachable");
  } catch (e) {
    console.log("loop saw", seen.join(","), "then the error:", e === boom);
  }
  console.log("body:", (await rejection(new Response(partway()).arrayBuffer())) === boom);

  // A pull that answers nothing and throws is the same failure: the read
  // rejects with what was thrown instead of the throw reaching the reader.
  const thrower = new ReadableStream<string>({
    pull(): void {
      throw boom;
    },
  });
  console.log("a pull that throws:", (await rejection(thrower.getReader().read())) === boom);
}

// --------------------------------------------------------- an async `start`

async function starting(): Promise<void> {
  let finish: (() => void) | undefined;
  let pulls = 0;
  const s = new ReadableStream<string>({
    async start(c) {
      c.enqueue("from start");
      await new Promise<void>((resolve) => {
        finish = resolve;
      });
      console.log("  start is over");
    },
    pull(c): void {
      pulls++;
      c.enqueue("from pull " + pulls);
    },
  });
  await turn();
  // What `start` enqueued is readable while it is still running, and nothing
  // is pulled to replace it until it has finished.
  const reader = s.getReader();
  const early = await reader.read();
  await turn();
  console.log("read", early.value + ", pulled", pulls);
  if (finish !== undefined) finish();
  await turn();
  console.log("after start, pulled", pulls);
  const next = await reader.read();
  console.log("read", next.value);

  const refused = new ReadableStream<string>({
    async start() {
      await turn();
      throw "start said no";
    },
    pull(): void {
      console.log("unreachable: a stream whose start rejected was pulled");
    },
  });
  console.log("a start that rejects:", await rejection(refused.getReader().read()));
}

// ------------------------------------------- the same rules without `async`

// A function that hands back somebody else's promise is a `pull` that answers
// one, whatever it is called.
async function refill(c: ReadableStreamDefaultController<string>, label: string): Promise<void> {
  await turn();
  c.enqueue(label);
  c.close();
}

async function unmarked(): Promise<void> {
  const delegated = new ReadableStream<string>({
    pull: (c) => refill(c, "from a promise it was handed"),
  });
  const reader = delegated.getReader();
  const step = await reader.read();
  const end = await reader.read();
  console.log("delegated:", step.value, "then done:", end.done);

  // And a source that answers nothing is asked on the same schedule: ahead of
  // its consumer, up to the mark, a pull a turn.
  let pulls = 0;
  const eager = new ReadableStream<string>({
    pull(c): void {
      pulls++;
      c.enqueue("eager " + pulls);
    },
  }, { highWaterMark: 3 });
  console.log("built, pulled", pulls);
  await turn();
  console.log("a turn later, pulled", pulls);
  const taker = eager.getReader();
  const one = await taker.read();
  await turn();
  console.log("took", one.value + ", pulled", pulls);
}

await relayed();
await paced();
await failing();
await starting();
await unmarked();

export {};
