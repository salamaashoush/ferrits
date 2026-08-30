const s = "  Hello, World  ";
console.log("[" + s.trim() + "]", s.trim().length);
console.log(s.trim().toUpperCase(), s.trim().toLowerCase());
console.log(s.indexOf("World"), s.includes("World"), s.trim().startsWith("Hello"));
console.log("a-b-c".split("-").join("+"));
console.log("ab".repeat(3), "7".padStart(3, "0"), "x".padEnd(4, "."));
console.log("a,b,a".replace("a", "Z"), "a,b,a".replaceAll("a", "Z"));
console.log("hello".slice(1, 3), "hello".charAt(1), "hello".charCodeAt(0));

const nums = [5, 3, 9, 1, 7];
console.log("map:", nums.map((n) => n * 2).join(","));
console.log("filter:", nums.filter((n) => n > 4).join(","));
console.log("reduce:", nums.reduce((a, n) => a + n, 0));
// The index is the callback's third parameter, and the lowering used to pass
// only two: this answered 0 while node answered 65, because `i` was a
// parameter nothing had written.
console.log("reduce index:", nums.reduce((a, n, i) => a + n * i, 0));
console.log("some/every:", nums.some((n) => n > 8), nums.every((n) => n > 0));
console.log("find/findIndex:", nums.find((n) => n > 4), nums.findIndex((n) => n > 4));
console.log("indexOf/includes:", nums.indexOf(9), nums.includes(4));
console.log("slice/concat:", nums.slice(1, 3).join(","), nums.concat([0]).length);
nums.sort((a, b) => a - b);
console.log("sorted:", nums.join(" "));
console.log("reversed:", nums.reverse().join(" "));

let total = 0;
nums.forEach((n) => { total = total + n; });
console.log("forEach total:", total);

const words = ["pear", "apple", "fig"];
console.log("sorted words:", words.sort((a, b) => a.localeCompare(b)).join(","));

const m = new Map<string, number>();
m.set("a", 1); m.set("b", 2); m.set("a", 10);
console.log("map size:", m.size, "get a:", m.get("a"), "has c:", m.has("c"));
console.log("keys:", Array.from(m.keys()).join(","), "values:", [...m.values()].join(","));
for (const k of m.keys()) { console.log("  key:", k, "->", m.get(k)); }
m.delete("a");
console.log("after delete:", m.size, m.get("a") === null, m.get("a") === undefined);

const set = new Set<string>();
set.add("x"); set.add("y"); set.add("x");
console.log("set size:", set.size, set.has("y"), [...set.values()].join(","));

console.log(parseInt("42"), parseFloat("3.5"), Number("2.5"), String(7), isNaN(Number("zz")));
console.log((3.14159).toFixed(2), (255).toString());

const it = m.keys();
const first = it.next();
console.log("iter next:", first.done, first.value);
console.log("empty pop:", ([] as number[]).pop());
