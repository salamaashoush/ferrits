// `Partial<T>` written above the interface it maps. The members of an
// interface declared further down are not known where the mapping is read,
// and mapping none of them answered an empty type for good.

interface Experimental {
  resolvePool?: number;
  linkPool?: Partial<LinkPoolConfig>;
  needed?: Required<Loose>;
}
interface LinkPoolConfig { size: number; packages: number; files: number }
interface Loose { a?: number; b?: string }
interface Options { dir?: string; experimental?: Experimental }

function sized(options: Options): boolean {
  const { linkPool } = options.experimental ?? {};
  if (linkPool !== undefined && (linkPool === null || typeof linkPool !== "object")) {
    throw new Error("experimental.linkPool takes an object");
  }
  return !!linkPool?.size;
}
console.log(sized({}), sized({ experimental: { linkPool: { size: 8 } } }), sized({ experimental: { linkPool: {} } }));

const pool: Partial<LinkPoolConfig> = { files: 3 };
console.log(pool, pool.size, Object.keys(pool));
const all: Experimental = { needed: { a: 1, b: "two" }, linkPool: pool };
console.log(all.needed?.a, all.needed?.b.length, JSON.stringify(all));
