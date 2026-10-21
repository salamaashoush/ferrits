// A `reduce` seeded with a value `tsc` types as `any` accumulates at the type
// the call is read as, which is where `tsc` takes the accumulator from.
const createNullObject = () => Object.create(null);
type ParamIndexMap = Record<string, number>;
const pairs: [string, number][] = [["salama", 1], ["ashoush", 2]];
const built: [string, ParamIndexMap][] = [
  [
    "h",
    pairs.reduceRight((map, [key], i) => {
      map[key] = i * 10;
      return map;
    }, createNullObject()),
  ],
];
for (const [handler, map] of built) console.log(handler, map, Object.keys(map));
