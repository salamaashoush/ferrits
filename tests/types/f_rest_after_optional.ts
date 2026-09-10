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
