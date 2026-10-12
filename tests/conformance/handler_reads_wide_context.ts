interface Arg {
  readonly type: "string" | "number" | "boolean";
  readonly required?: boolean;
  readonly many?: boolean;
}
type Args = Record<string, Arg>;
type Held<Many, Type> = Many extends true ? string[] : Type extends "boolean" ? boolean : Type extends "number" ? number : string;
type Needed<A extends Arg, V> = A["required"] extends true ? V : V | undefined;
type Parsed<T extends Args> = { [K in keyof T]: Needed<T[K], Held<T[K]["many"], T[K]["type"]>> };

interface Context<T extends Args = Args> {
  readonly raw: readonly string[];
  readonly args: Parsed<T>;
  readonly command: Command<T>;
  readonly source?: string;
  notes: Record<string, unknown>;
}
interface Command<T extends Args = Args> {
  readonly name: string;
  readonly args?: T;
  run?(context: Context<T>): void;
}

function define<const T extends Args>(command: Command<T>): Command<T> {
  return command;
}

// Compiled once, at the widest `T`: the context is built for any command
// and handed to a handler written against one command's arguments.
function runCommand<T extends Args>(command: Command<T>, args: Parsed<T>, raw: readonly string[], source?: string): Record<string, unknown> {
  const context: Context<T> = { raw, args, command, source, notes: {} };
  if (command.run) {
    command.run(context);
  }
  return context.notes;
}

const add = define({
  name: "add",
  args: {
    text: { type: "string", required: true },
    count: { type: "number" },
    tag: { type: "string", many: true },
  },
  run(context) {
    const tags = context.args.tag ?? [];
    console.log("add", context.args.text, context.args.count ?? 1, tags.length, tags.join("+"));
    const declared = context.command.args;
    console.log("  by", context.command.name, declared === undefined ? "" : Object.keys(declared).join(","), context.raw.length, context.source ?? "nowhere");
    context.notes.added = context.args.text;
  },
});
const list = define({
  name: "list",
  args: { all: { type: "boolean" } },
  run(context) {
    console.log("list", context.args.all === true, context.command === list, context.source);
    context.notes.listed = true;
  },
});

const table: Record<string, Command<any>> = { add, list };

function parse(command: Command, argv: readonly string[]): Record<string, string | number | boolean | string[]> {
  const out: Record<string, string | number | boolean | string[]> = {};
  for (let i = 0; i + 1 < argv.length; i += 2) {
    const key = argv[i]!;
    const value = argv[i + 1]!;
    const arg = command.args?.[key];
    if (arg === undefined) {
      continue;
    }
    if (arg.many === true) {
      const held = out[key];
      out[key] = Array.isArray(held) ? [...held, value] : [value];
    } else {
      out[key] = arg.type === "boolean" ? value === "true" : arg.type === "number" ? Number(value) : value;
    }
  }
  return out;
}

function main(name: string, argv: readonly string[], source?: string): void {
  const command: Command | undefined = table[name];
  if (command === undefined) {
    console.log("no such command", name);
    return;
  }
  const notes = runCommand(command, parse(command, argv), argv, source);
  console.log("  notes", JSON.stringify(notes));
}

main("add", ["text", "hello", "count", "3", "tag", "a", "tag", "b"], "argv");
main("add", ["text", "again"]);
main("list", ["all", "true"], "argv");
main("list", []);
main("nope", []);

// The same reads without a handler between: an array and a record that
// reached an `unknown` from a typed value, read back at a type.
const wide: unknown = ["x", "y", "z"];
const narrow = wide as string[];
console.log(narrow.length, narrow.join(""));
const counts: Record<string, number> = { one: 1, two: 2 };
const held: unknown = counts;
const back = held as { one: number; two: number; three?: number };
console.log(back.one + back.two, back.three);
