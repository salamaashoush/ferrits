// `as const` over an object whose properties are not all written as
// literals: a name, a member read, a spread. Each part keeps the literal
// types it has, so the object fits a type that declares those literals.
type Group = "dependencies" | "devDependencies" | "optionalDependencies";
interface AddOptions {
  group?: Group;
  exact?: boolean;
  tag?: "stable" | "next";
  dir?: string;
}

function describe(options: AddOptions): string {
  return `${options.group ?? "dependencies"} ${options.exact} ${options.tag ?? "-"} ${options.dir ?? "."}`;
}

function pick(dev: boolean, optional: boolean, cli: { exact?: boolean; dir?: string }): string {
  const group = dev ? "devDependencies" : optional ? "optionalDependencies" : undefined;
  const base = { dir: cli.dir };
  const options = { ...base, group, exact: cli.exact, tag: "next" } as const;
  const held: AddOptions = options;
  return `${describe(held)} | ${describe(options)} | ${options.tag}`;
}

console.log(pick(true, false, { exact: true, dir: "d" }));
console.log(pick(false, true, {}));
console.log(pick(false, false, { exact: false }));

// A literal among them is still the literal, and a number stays a number.
const count = 3;
const mixed = { kind: "fixed", count, flag: true } as const;
const kind: "fixed" = mixed.kind;
const three: 3 = mixed.count;
console.log(kind, three, mixed.flag);

export {};
