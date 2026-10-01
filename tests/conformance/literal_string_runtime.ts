type K = "sha1" | "sha512";
const s: string = ["sha", "512"].join("");
const k = s as K;
console.log(k === "sha512", k == "sha512", ["sha1", "sha512"].indexOf(k));
const set = new Set<K>(["sha512"]);
console.log(set.has(k));
const map = new Map<K, number>([["sha512", 1]]);
console.log(map.get(k));
switch (k) {
  case "sha1": console.log("one"); break;
  case "sha512": console.log("five"); break;
}
const rec: Record<K, number> = { sha1: 1, sha512: 2 };
console.log(rec[k]);
const list: K[] = ["sha1", "sha512"];
console.log(list.includes(k), list.indexOf(k), list.lastIndexOf(k));
