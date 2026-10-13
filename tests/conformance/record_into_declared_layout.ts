// A value of no declared properties going where a layout is declared: a
// record, an `unknown`, an `object`. Each property the layout names is asked
// of it, and whatever else it holds goes with the copy as it does in node.
export {};

interface PoolConfig { size: number; packages: number; files: number }
function defaults(): PoolConfig {
  return { size: 4, packages: 200, files: 6000 };
}

// `Object.fromEntries` answers a record, spread over the defaults it overrides.
function configured(given: Partial<PoolConfig> | undefined): PoolConfig {
  const kept = Object.entries(given ?? {}).filter(([, value]) => value !== undefined);
  const pool: PoolConfig = { ...defaults(), ...Object.fromEntries(kept) };
  return pool;
}
console.log(configured(undefined));
console.log(configured({ size: 8, files: undefined }));
console.log(JSON.stringify(configured({ packages: 7 })));

// A record of anything, which may name more than the layout does.
const overrides: Record<string, unknown> = { files: 1, colour: "red", size: 2 };
const widened: PoolConfig = { ...defaults(), ...overrides };
console.log(JSON.stringify(widened), widened.files, Object.keys(widened));

// The same through `any`, before and after what the literal writes itself.
const loose: any = JSON.parse('{"nested":{"a":[1,2]},"packages":9}');
const first: PoolConfig = { ...loose, size: 1, files: 2 };
const last: PoolConfig = { size: 1, files: 2, packages: 3, ...loose };
console.log(JSON.stringify(first), JSON.stringify(last));
const nothing: any = undefined;
const untouched: PoolConfig = { ...defaults(), ...nothing };
console.log(JSON.stringify(untouched));

// An `object` is a record or an object of some layout, and spreads either.
interface BinPkg { name?: string; bin?: unknown; directories?: { bin?: string } }
function describe(pkg: BinPkg): string {
  return `${typeof pkg.name} ${typeof pkg.bin} ${JSON.stringify(pkg)}`;
}
function named(pkg: object, name: string): string {
  return describe({ name, ...pkg });
}
console.log(named({ bin: { tool: "cli.js" } }, "n"));
console.log(named(JSON.parse('{"bin":"main.js","name":"theirs","files":["a"]}') as Record<string, unknown>, "ours"));

// And goes where every member a type names is optional, read a member at a
// time as an `unknown` would be.
async function read(text: string): Promise<object> {
  const value: unknown = JSON.parse(text);
  if (value === null || typeof value !== "object") throw new Error("not an object");
  return value;
}
console.log(describe((await read('{"name":"x","bin":"cli.js","version":"1.0.0"}').catch(() => undefined)) ?? {}));
console.log(describe((await read("7").catch(() => undefined)) ?? {}));

// Into a record, where there is room for everything.
function environment(base: Record<string, string>, extra: object): Record<string, unknown> {
  return { ...base, ...extra };
}
console.log(environment({ HOME: "/h", PATH: "/bin" }, { PATH: "/usr/bin", DEBUG: true }));

// An `object` asserted to a type whose members are optional.
function sized(pool: object | undefined): boolean {
  const config = pool as { size?: number } | undefined;
  return !!config?.size;
}
console.log(sized({ size: 3 }), sized({ other: 1 }), sized(undefined));
