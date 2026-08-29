// Turning a number into a string, which every log line, every concatenation
// and every document pays for.
//
// What was here answered it by running `snprintf("%.*e")` and `strtod` at
// rising precision until the result read back as the same double: correct, and
// about a microsecond a number. Three ways of doing it were measured against
// each other on this machine over the same half million values, agreeing on
// every one:
//
//     snprintf loop   ~1052 ns
//     ryu                18 ns
//     dragonbox           7 ns
//
// Dragonbox is what `runtime/dtoa.cpp` uses. An integer small enough to be
// exact skips even that, because its own digits are the answer, which is why
// this loop has both an integer and a fraction in it.
const N = 300000;
let sink = 0;
for (let i = 0; i < 20000; i++) sink += ("" + i).length;
const start = Date.now();
for (let i = 0; i < N; i++) sink += ("" + i).length + ("" + (i * 1.5)).length;
console.log("numstr:" + (Date.now() - start));
console.log("check:" + sink);
