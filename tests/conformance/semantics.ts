// tsc-diverges: TS2873 -- `0 || 1` and `"" || "x"` are pinning that `||`
// falls back on any falsy value, unlike `??`. tsc reports the constant left
// operand as always falsy, which is exactly what is being tested.
// numeric formatting and edge values
console.log(0.1 + 0.2, 1 / 3, 1e21, 1e-7, -0, 1 / 0, -1 / 0, 0 / 0);
console.log((123.456).toFixed(1), (0.5).toFixed(0), (1.005).toFixed(2), (-1.5).toFixed(0));
console.log(5 % 3, -5 % 3, 5 % -3, 2 ** 10, 2 ** 0.5);
console.log(7 / 2, Math.trunc(-7 / 2), Math.floor(-7 / 2), (7 / 2) | 0);
console.log(1e9 * 1e9, Number.MAX_SAFE_INTEGER === 9007199254740991);
// string <-> number
console.log("5" + 3, 5 + "3", "" + 1.5, String(-0), `${1 / 3}`);
console.log(parseInt("08"), parseInt("0x1f"), parseInt("12abc"), parseInt("abc"));
console.log(parseFloat("3.9kg"), Number(""), Number(" 42 "), Number("4e2"));
// comparison
console.log(1 < 2, "a" < "b", "Z" < "a", "10" === "10");
// bitwise
console.log(-1 >>> 0, 1 << 31, (1 << 31) >> 31, 5 & 3, 5 | 3, 5 ^ 3, ~5);
// logical
console.log(0 || 1, "" || "x", 1 && 2, null || 3);
