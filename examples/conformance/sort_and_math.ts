const nums = [10, 1, 2, 20, 3];
console.log("default sort:", [...nums].sort().join(","));
console.log("numeric sort:", [...nums].sort((a, b) => a - b).join(","));
const strs = ["b", "A", "a", "B"];
console.log("string sort:", [...strs].sort().join(","));
console.log("min/max NaN:", Math.min(1, NaN), Math.max(NaN, 2), Math.min(3, 4));
console.log("abs/floor:", Math.abs(-2.5), Math.floor(-2.5), Math.round(-2.5), Math.round(2.5));
