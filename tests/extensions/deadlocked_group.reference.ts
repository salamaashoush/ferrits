// exits: 13
// not-in-conformance: bun hangs on an `await` nothing can settle, so this is
// checked against node alone, in `just conformance`.
// The reference for `deadlocked_group.ts`. There is no scope here to wait on
// the child, so the wait is written as the top-level `await` it comes to:
// nothing can settle it, and node prints nothing and exits 13.

function never(): Promise<number> {
  return new Promise<number>(() => {});
}

async function main(): Promise<void> {
  const r = await never();
  console.log("unreachable", r);
}

await main();

export {};
