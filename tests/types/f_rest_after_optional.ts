// A rest parameter after an optional one, which is node's own signature for
// `console.timeLog`. It was refused along with a default, and the two are not
// the same question: the body decides whether to run a default from the count
// the call appends, and a call packing a rest appends none, but an optional's
// absence is a value the slot holds, so the call pads it with `undefined`.
//
// The count went with it. A signature with a rest reserved one anyway, which
// declared a parameter no caller passes, and what the body read for it was
// whatever the register held.
function timeLog(label?: string, ...args: ReadonlyArray<number>): string {
  return `${label ?? "-"}:${args.join(",")}`;
}

class Log {
  constructor(readonly prefix: string) {}
  say(label?: string, ...args: ReadonlyArray<number>): string {
    return `${this.prefix}${label ?? "-"}:${args.join(",")}`;
  }
}

const arrow = (label?: string, ...args: ReadonlyArray<number>): string =>
  `${label ?? "-"}:${args.join(",")}`;

async function later(
  label?: string,
  ...args: ReadonlyArray<number>
): Promise<string> {
  return `${label ?? "-"}:${args.join(",")}`;
}

const l = new Log(">");
console.log(timeLog(), timeLog("a"), timeLog("a", 1, 2));
console.log(l.say(), l.say("b"), l.say("b", 3));
console.log(arrow(), arrow("c"), arrow("c", 4, 5));
later().then((s) => console.log(s));
later("d", 6).then((s) => console.log(s));
