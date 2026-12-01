const nums = [1, 2, 3, 4, 5];

const byParityMap = Map.groupBy(nums, (n) => (n % 2 === 0 ? "even" : "odd"));
console.log(byParityMap);

const byModMap = Map.groupBy(nums, (n) => n % 2);
console.log(byModMap);

const byParityObj = Object.groupBy(nums, (n) => (n % 2 === 0 ? "even" : "odd"));
console.log(byParityObj);

const byIndexObj = Object.groupBy(nums, (_n, i) => (i < 2 ? "first" : "rest"));
console.log(byIndexObj);

const byLenSet = Object.groupBy(new Set(["a", "bb", "c", "dd"]), (s) => s.length);
console.log(byLenSet);

interface Item {
  name: string;
  kind: string;
}
const items: Item[] = [
  { name: "apple", kind: "fruit" },
  { name: "carrot", kind: "veg" },
  { name: "banana", kind: "fruit" },
];
const grouped = Map.groupBy(items, (it) => it.kind);
console.log(grouped.get("fruit")?.map((x) => x.name).join(","));
console.log(grouped.get("veg")?.map((x) => x.name).join(","));
console.log(Map.groupBy([] as number[], (n) => n).size);
console.log(Object.groupBy([] as number[], (n) => String(n)));
