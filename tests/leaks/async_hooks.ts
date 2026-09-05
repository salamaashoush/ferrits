// Contexts and channels made and let go of again, which is what a server does
// per request.
//
//   ./target/release/tsllvm build --stats examples/leaks/async_hooks.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes.
//
// An `AsyncLocalStorage` frame holds its store through the counting operations
// for its type, and there are three ways it can go wrong that `--rc-check`
// cannot see: the frame takes a reference the caller still owns, the chain a
// frame keeps to the one before it is never given back, and a task that
// captured a context is freed without releasing it. The last of those is the
// one that only shows at two sizes: a task per turn each holding a chain.
//
// The channel names are constant on purpose. Channels are interned by name and
// never freed, which is written down in `ROADMAP.md`, so a name per turn would
// grow the registry and read as a leak that is really a design decision.
import { AsyncLocalStorage, AsyncResource } from "node:async_hooks";
import dc from "node:diagnostics_channel";

interface Store {
  id: number;
  tags: string[];
}

interface Event {
  turn: number;
  note: string;
}

const TURNS = Number(process.argv[2] ?? "500");
const als = new AsyncLocalStorage<Store>();
const channel = dc.channel<Event>("leaks.turn");
const traced = dc.tracingChannel<Event>("leaks.traced");

channel.subscribe((message, name) => {
  sink += message.note.length + name.length;
});

let sink = 0;

async function inside(): Promise<number> {
  await new Promise<void>((resolve) => {
    setTimeout(() => resolve(), 0);
  });
  const s = als.getStore();
  return s ? s.tags.length : 0;
}

async function main(): Promise<void> {
  for (let i = 0; i < TURNS; i++) {
    // A store the frame has to keep, holding a value of its own.
    const store: Store = { id: i, tags: ["alpha", "beta"] };

    // Read back inside, which takes a reference of its own.
    als.run(store, () => {
      const s = als.getStore();
      if (s) {
        sink += s.tags.length;
      }
    });

    // Across an `await`, which is the case a task's captured context is for.
    sink += await als.run(store, () => inside());

    // Nested, so the chain is two deep and both links have to come back.
    als.run(store, () => {
      als.run({ id: i + 1, tags: ["gamma"] }, () => {
        const s = als.getStore();
        sink += s ? s.id : 0;
      });
    });

    // A body that throws, whose frame is released on the unwind edge rather
    // than the ordinary one.
    try {
      als.run(store, () => {
        throw new Error("turn " + String(i));
      });
    } catch (e) {
      sink += (e as Error).message.length;
    }

    // A resource, which is a reference to the whole chain.
    const res = new AsyncResource("leaks");
    res.runInAsyncScope(() => {
      sink += 1;
    });

    // A message that reaches a subscriber, and one that reaches nobody.
    channel.publish({ turn: i, note: "seen" });
    traced.start.publish({ turn: i, note: "dropped" });
    if (traced.hasSubscribers) {
      sink += 1;
    }
  }
  console.log("turns:", TURNS, "sink:", sink);
}

main();
export {};
