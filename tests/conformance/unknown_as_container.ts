interface Item { id: number; tags: string[]; note?: string }
interface Config { name: string; ports: number[]; owner: { email: string; admin: boolean }; limits: Record<string, number> }

const names = JSON.parse('["a","b","c"]') as string[];
console.log(names[0], names.length, names.join("+"), names.map((n) => n.toUpperCase()));

const numbers = JSON.parse("[1,2,3.5]") as number[];
console.log(numbers.reduce((a, b) => a + b, 0), numbers.indexOf(2), Math.max(...numbers));

const annotated: boolean[] = JSON.parse("[true,false,true]");
console.log(annotated.filter((b) => b).length, annotated);

const items = JSON.parse('[{"id":1,"tags":["x","y"]},{"id":2,"tags":[],"note":"n"}]') as Item[];
for (const item of items) {
  console.log(item.id, item.tags.length, item.note ?? "none", Object.keys(item), JSON.stringify(item));
}

const config = JSON.parse(
  '{"name":"api","ports":[80,443],"owner":{"email":"me@example.com","admin":true},"limits":{"rps":100,"burst":250}}',
) as Config;
console.log(config.name, config.ports[1], config.owner.email, config.owner.admin, config.limits["burst"], Object.keys(config.limits));
console.log(JSON.stringify(config));

const grid = JSON.parse("[[1,2],[3],[]]") as number[][];
console.log(grid.length, grid[0]![1], grid.map((row) => row.length), grid.flat());

const counts = JSON.parse('{"a":1,"b":2}') as Record<string, number>;
let total = 0;
for (const key of Object.keys(counts)) total += counts[key] ?? 0;
console.log(total, counts["a"], counts["missing"]);

const maybe = JSON.parse("null") as string[] | null;
const some = JSON.parse('["z"]') as string[] | null;
console.log(maybe === null, some?.[0]);

const held: unknown = JSON.parse('["p","q"]');
if (Array.isArray(held)) {
  const strings = held as string[];
  console.log(strings.length, strings[1]);
}

// The same documents where the compiler cannot read them, which is the reader
// it emits for the type rather than the value it writes out.
function later(text: string): string {
  return text.trim();
}
const lateItems = JSON.parse(later(' [{"note":"late","tags":["t"],"id":7,"extra":[1,{"x":null}]},{"id":8,"tags":[]}] ')) as Item[];
for (const item of lateItems) {
  console.log(item.id, item.tags, item.note ?? "none", "note" in item);
}
const lateConfig = JSON.parse(
  later('{"limits":{"a":1.5,"b":-2e3},"owner":{"admin":false,"email":"x@example.com"},"ports":[8080],"name":"late \\u00e9 \\"q\\""}'),
) as Config;
console.log(lateConfig.name, lateConfig.ports, lateConfig.owner.admin, lateConfig.limits["a"], lateConfig.limits["b"]);
const lateGrid: number[][] = JSON.parse(later("[[0.5,1],[],[2]]"));
console.log(lateGrid, lateGrid[0]![0]! + lateGrid[2]![0]!);
const lateNull = JSON.parse(later(" null ")) as string[] | null;
console.log(lateNull);
for (const bad of ['[1,2', '{"id":1,"tags":[],}', '[1,]', '{"id" 1}', "[1] x", "", '["a\\u12"]']) {
  try {
    const parsed = JSON.parse(later(bad)) as number[];
    console.log("parsed", parsed.length);
  } catch (error) {
    console.log(error instanceof Error ? error.name + ": " + error.message : "?");
  }
}

async function load(ids: number[]): Promise<string[]> {
  return ids.map((id) => `item-${id}`);
}
async function main() {
  const [first, second] = await Promise.all([load([1, 2]), load([3])]);
  console.log(first, second, first.length + second.length);
}
main();
