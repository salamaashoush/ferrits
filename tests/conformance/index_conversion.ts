// Every index goes through ECMAScript's ToIntegerOrInfinity before it is used.
// A C cast from a double that is NaN or out of range is undefined, and the two
// architectures this compiler targets disagree about what it produces, so this
// pins the answers rather than leaving them to the hardware.

const s = "hello";

console.log(s.charCodeAt(NaN));
console.log(s.charCodeAt(Infinity));
console.log(s.charCodeAt(-Infinity));
console.log(s.charCodeAt(-1));
console.log(s.charCodeAt(1.9));
console.log(s.charCodeAt(4));
console.log(s.charCodeAt(5));

console.log("[" + s.charAt(NaN) + "]");
console.log("[" + s.charAt(Infinity) + "]");
console.log("[" + s.charAt(-1) + "]");
console.log("[" + s.charAt(1.9) + "]");
console.log("[" + s.charAt(4) + "]");

console.log("[" + "ab".repeat(0) + "]");
console.log("[" + "ab".repeat(2.9) + "]");
console.log("[" + "ab".repeat(NaN) + "]");

console.log("[" + s.padStart(NaN, "-") + "]");
console.log("[" + s.padStart(2, "-") + "]");
console.log("[" + s.padStart(8.7, "-") + "]");
console.log("[" + s.padEnd(8, "xy") + "]");

console.log("[" + s.slice(NaN) + "]");
console.log("[" + s.slice(NaN, 3) + "]");
console.log("[" + s.substring(1.9, 4.2) + "]");
console.log(s.indexOf("l"));
