// What `then`'s callback answers is the callback's to say, so the chained
// promise settles with it. The contextual hint used to write `void` in that
// position and the body's own answer was discarded, which made every `then`
// a `Promise<void>` and every `await` of one a value that was not there.

async function main(): Promise<void> {
  const p: Promise<string> = Promise.resolve("a");

  const upper: Promise<string> = p.then((s) => s.toUpperCase());
  const len = p.then((s) => s.length);
  const chained = p.then((s) => s + "!").then((s) => s.length);

  console.log(await upper, await len, await chained);

  // A body that answers with nothing still answers with nothing.
  const nothing = p.then((s) => {
    console.log("saw", s);
  });
  await nothing;

  // And a promise that settles with nothing hands its callback nothing, which
  // does not stop the callback from answering.
  const empty: Promise<void> = Promise.resolve();
  console.log(await empty.then(() => 42));
}

main();
