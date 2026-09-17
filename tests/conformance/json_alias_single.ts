type Json = string | number | boolean | null | Json[] | { [k: string]: Json };
function depth(j: Json): number {
  if (Array.isArray(j)) return 1 + Math.max(0, ...j.map(depth));
  if (typeof j === "object" && j !== null) return 1 + Math.max(0, ...Object.values(j).map(depth));
  return 0;
}
const doc: Json = JSON.parse('{"a":[1,{"b":[true,null,{"c":"x"}]}],"d":"e"}');
console.log(depth(doc));
