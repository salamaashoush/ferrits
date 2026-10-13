// engine-lacks: browser an end of its own, a page staying up when its loop empties, so the `exit` listener this prints from never runs
// `process.getActiveResourcesInfo()`: node's name for each timer and each
// immediate that is keeping the loop up, timers first.
//
// A `Timeout` is a `setTimeout` or a `setInterval` that is referenced and not
// cleared. It is still one inside its own callback and stops being one when
// the callback returns, so a tick queued from a one-shot no longer sees it. An
// `Immediate` is the other way round: it comes off the count before its
// callback runs.
//
// Nothing is printed until the last reading is taken. Node lists the standard
// streams too once one has been written to, a `PipeWrap` or a `TTYWrap` or
// nothing at all depending on what the descriptor is, which is the machine's
// to say and not this file's.

const log: string[] = [];
function snap(label: string): void {
  log.push(`${label}: [${process.getActiveResourcesInfo().join(",")}]`);
}

function counted(): void {
  snap("start");
  const t = setTimeout((): void => {}, 100000);
  snap("timeout");
  const i = setInterval((): void => {}, 100000);
  snap("interval");
  const im = setImmediate((): void => {});
  snap("immediate");

  // `unref` takes one off the list and `ref` puts it back; twice is once.
  t.unref();
  t.unref();
  snap("timeout unref");
  t.ref();
  snap("timeout ref");
  im.unref();
  snap("immediate unref");
  im.ref();
  snap("immediate ref");

  // Cleared is gone, and a `ref` after that brings nothing back.
  clearTimeout(t);
  t.ref();
  snap("timeout cleared");
  clearInterval(i);
  snap("interval cleared");
  clearImmediate(im);
  im.ref();
  snap("immediate cleared");

  process.nextTick((): void => snap("in a tick"));
  queueMicrotask((): void => snap("in a microtask"));
  setImmediate((): void => {
    snap("in an immediate");
    setImmediate((): void => {
      snap("in the immediate it queued");
      oneShot();
    });
    snap("after queueing one");
  });
  snap("end of the first turn");
}

function oneShot(): void {
  setTimeout((): void => {
    snap("in a one-shot");
    process.nextTick((): void => snap("in a tick after it"));
    queueMicrotask((): void => {
      snap("in a microtask after it");
      repeating();
    });
  }, 1);
  snap("armed a one-shot");
}

function repeating(): void {
  let turns = 0;
  const every = setInterval((): void => {
    turns++;
    snap(`in an interval, turn ${turns}`);
    if (turns === 2) {
      clearInterval(every);
      snap("after it cleared itself");
      itself();
    }
  }, 1);
}

// A timer's own handle, used from inside its callback.
function itself(): void {
  const own = setTimeout((): void => {
    own.unref();
    snap("unref from inside");
    own.ref();
    snap("ref from inside");
    clearTimeout(own);
    snap("cleared from inside");
    several();
  }, 1);
}

function several(): void {
  const a = setTimeout((): void => {}, 100000);
  const b = setTimeout((): void => {}, 100000);
  const c = setImmediate((): void => {});
  const d = setImmediate((): void => {});
  snap("two of each");
  clearTimeout(a);
  clearImmediate(c);
  snap("one of each");
  clearTimeout(b);
  clearImmediate(d);
  snap("none");

  // The shape a program reporting what kept it up writes: the global held in
  // a name, the member called if it is there, from an `exit` listener.
  const proc = globalThis.process;
  process.on("exit", (): void => {
    log.push(`at exit: [${proc.getActiveResourcesInfo?.().join(",")}]`);
    console.log(log.join("\n"));
  });
}

counted();
