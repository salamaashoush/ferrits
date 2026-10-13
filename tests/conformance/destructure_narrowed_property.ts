// A property read by a binding pattern is what a read of it would be where
// the pattern stands: narrowed by a store or a test on the way there.
interface Cli {
  command?: string;
  count?: number;
  flag?: boolean;
  specs: string[];
  nested?: { depth?: number };
}

function stored(cli: Cli): string[] {
  cli.command ??= "install";
  cli.count ??= 2;
  const { command, count, specs, ...own } = cli;
  cli.specs = ["npm", command, ...specs];
  return [command.toUpperCase(), String(count + 1), String(Object.keys(own).length), ...cli.specs];
}
console.log(stored({ specs: ["a"] }), stored({ command: "add", count: 5, specs: [], flag: true }));

function tested(cli: Cli): string {
  if (cli.command && cli.count !== undefined && typeof cli.flag === "boolean") {
    const { command, count, flag } = cli;
    return command.padEnd(count, ".") + (flag ? "!" : "?");
  }
  const { command, count, flag } = cli;
  return `${command ?? "none"} ${count ?? -1} ${flag ?? "unset"}`;
}
console.log(tested({ specs: [] }), tested({ command: "go", count: 4, flag: true, specs: [] }));

function renamed(cli: Cli): number {
  if (cli.count === undefined) return 0;
  const { count: n, command: c = "default" } = cli;
  return n * 2 + c.length;
}
console.log(renamed({ specs: [] }), renamed({ count: 3, specs: [] }), renamed({ count: 3, command: "ab", specs: [] }));

function inner(cli: Cli): number {
  if (!cli.nested) return -1;
  const { nested } = cli;
  nested.depth ??= 7;
  const { depth } = nested;
  return depth + 1;
}
console.log(inner({ specs: [] }), inner({ specs: [], nested: {} }), inner({ specs: [], nested: { depth: 1 } }));
