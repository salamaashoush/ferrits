// The shapes table-driven unwinding has to get right, each of which broke
// something on the way in.
//
// `examples/exceptions.ts` covers what a `try` does. This covers what happens
// to the frames an exception passes *through*: they run landing pads that
// release whatever they were holding, and the answers have to be node's.
// `examples/leaks/throw_across_frames.ts` is the same shape measured rather
// than compared.

// A constructor is the program's own code and can throw. It is not a call in
// the source, so it was the one call site with no unwind edge, and this was
// silently uncaught.
class Positive {
  value: number;
  constructor(n: number) {
    if (n <= 0) { throw new Error("not positive: " + n); }
    this.value = n;
  }
}

function build(n: number): string {
  const held = "building " + n;
  try {
    const p = new Positive(n);
    return held + " -> " + p.value;
  } catch (e) {
    return held + " failed: " + (e instanceof Error ? e.message : String(e));
  }
}

// A value held across a call that throws past this frame. The release sits
// after the call, so without a pad the frame's string and array are stranded.
function holder(n: number): number {
  const label = "holder " + n;
  const parts = [n, n + 1];
  boom(n);
  return label.length + parts.length;
}

function boom(n: number): number {
  if (n >= 0) { throw new Error("boom " + n); }
  return n;
}

// A throw out of a callback, which reaches the caller through the runtime's
// own loop.
function firstFailing(xs: number[]): string {
  try {
    const doubled = xs.map((x: number): number => {
      if (x === 3) { throw new Error("bad element " + x); }
      return x * 2;
    });
    return "all: " + doubled.join(",");
  } catch (e) {
    return "stopped: " + (e instanceof Error ? e.message : String(e));
  }
}

// A throw out of a comparator, which reaches the caller through the runtime's
// own frames and libc's `qsort`. The runtime's table said `sort` could not
// throw, and a helper that calls the program's own code always can: the `try`
// got no landing pad and the throw walked out of the process.
function sortThrows(xs: number[]): string {
  try {
    xs.sort((a: number, b: number): number => {
      if (a === 9 || b === 9) { throw new Error("comparator saw 9"); }
      return a - b;
    });
    return "sorted: " + xs.join(",");
  } catch (e) {
    return "sort stopped: " + (e instanceof Error ? e.message : String(e));
  }
}

// A `finally` with no `catch`, nested inside one that does catch. The inner
// pad only releases and has to let the exception carry on to the outer
// handler in the same function, which is a different landing pad clause.
function throughFinally(): string {
  const log: string[] = [];
  try {
    try {
      log.push("body");
      throw new Error("inner");
    } finally {
      log.push("finally");
    }
  } catch (e) {
    log.push("caught " + (e instanceof Error ? e.message : String(e)));
  }
  return log.join(",");
}

// Throwing again from inside a handler while that handler is still running.
// Pairing the C++ ABI's begin and end catch around a handler body makes this
// call std::terminate, which is why the runtime frees the exception itself.
function rethrowing(): string {
  try {
    try {
      throw new Error("first");
    } catch (e) {
      throw new Error("second, after " + (e instanceof Error ? e.message : String(e)));
    }
  } catch (e) {
    return (e instanceof Error ? e.message : String(e));
  }
}

// The value that was thrown, still named after the catch. A `throw` hands its
// reference to whoever catches it, so a local that is read again afterwards
// needs one of its own: without it a bare `catch` releases what it was given
// and the local's own release then gives back a block that has already gone.
// `--rc-check` calls that a drop of an object whose count is already negative,
// and the plain build reads freed memory and says nothing.
function thrownAndKept(): string {
  const held = new Error("kept");
  try {
    throw held;
  } catch {
    // Nothing binds it here, which is the shape that failed.
  }
  return held.message + ":" + held.message.length;
}

// The same value read from inside the handler, where the caught reference and
// the local are both live at once.
function thrownAndCompared(): boolean {
  const held = new Error("same");
  try {
    throw held;
  } catch (caught) {
    return caught === held;
  }
}

// Several frames deep, each holding something, so every one of them runs a pad.
function deep(n: number): string {
  const mine = "level " + n;
  if (n === 0) { throw new Error("bottom"); }
  return deep(n - 1) + mine;
}

console.log(build(3));
console.log(build(0));
try {
  holder(1);
} catch (e) {
  console.log("holder threw: " + (e instanceof Error ? e.message : String(e)));
}
console.log(firstFailing([1, 2, 4]));
console.log(firstFailing([1, 2, 3, 4]));
console.log(sortThrows([5, 3, 1, 7, 2]));
console.log(sortThrows([5, 3, 9, 1, 7, 2]));
console.log(throughFinally());
console.log(rethrowing());
console.log(thrownAndKept());
console.log(thrownAndCompared());
try {
  deep(4);
} catch (e) {
  console.log("deep: " + (e instanceof Error ? e.message : String(e)));
}

// A `try` that never throws must cost nothing and answer normally.
let total = 0;
for (let i = 0; i < 5; i++) {
  try {
    total = total + i;
  } finally {
    total = total + 10;
  }
}
console.log("total:", total);
