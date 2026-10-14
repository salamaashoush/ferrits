interface PoolConfig {
  size: number;
  packages: number;
  files: number;
}
interface Options {
  experimental?: { pool?: Partial<PoolConfig> };
}
function defaults(): PoolConfig {
  return { size: 4, packages: 200, files: 1000 };
}
function count(value: unknown, max = Number.MAX_SAFE_INTEGER): boolean {
  return Number.isInteger(value) && (value as number) >= 0 && (value as number) <= max;
}
function context(options: Options): PoolConfig {
  const { pool: given } = options.experimental ?? {};
  const set = Object.entries(given ?? {}).filter(([, value]) => value !== undefined);
  const pool: PoolConfig = { ...defaults(), ...Object.fromEntries(set) };
  if (!count(pool.size, 64) || !count(pool.packages) || !count(pool.files)) throw new Error("counts");
  return pool;
}
const half: Partial<PoolConfig> = { files: 9 };
console.log(context({}), context({ experimental: { pool: { size: 8, packages: undefined } } }));
console.log(context({ experimental: { pool: half } }), Object.values(half), Object.entries({ size: 1 } as Partial<PoolConfig>));
console.log(context(JSON.parse('{"experimental":{"pool":{"files":3}}}')));
// A value of another layout in the same slot makes the type a view, read
// through its table a key at a time.
const wider = { files: 2, size: 5 };
const viewed: Partial<PoolConfig> = wider;
console.log(Object.entries(viewed), Object.values(viewed), context({ experimental: { pool: viewed } }));
