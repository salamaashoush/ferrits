// What order timers fire in, which is not the order the delays suggest.
//
// node clamps any delay below one millisecond, and any that a 32-bit signed
// integer cannot hold, to one. So `setTimeout(f, 0)` and `setTimeout(f, 1)`
// are the same timer, and creation order is what separates them. Sorting on
// the delay alone put every zero ahead of every one, which is a different
// program.
//
// Nothing here measures elapsed time, because that is not reproducible. Every
// line is about order, which is.

console.log("sync first");

// A one and a zero, the zero created second. Both are one millisecond, so the
// one created first goes first.
setTimeout(() => { console.log("1: delay 1, created first"); }, 1);
setTimeout(() => { console.log("2: delay 0, created second"); }, 0);
setTimeout(() => { console.log("3: delay 0, created third"); }, 0);

// A fraction is below one and clamps as well.
setTimeout(() => { console.log("4: delay 0.4, created fourth"); }, 0.4);

// A negative delay, NaN, and anything past 2^31-1 take the same clamp, and
// none of them appears here: both engines print a warning to stderr for those
// and this comparison is byte-exact over both streams. They reach the branch
// that 0 and 0.4 already cover.

// Larger delays keep their order regardless of when they were made.
setTimeout(() => { console.log("7: delay 20, created fifth"); }, 20);
setTimeout(() => { console.log("5: delay 10, created sixth"); }, 10);
setTimeout(() => { console.log("6: delay 10, created seventh"); }, 10);

// A timer made inside a callback measures from when it was made, not from the
// start of the turn that made it.
setTimeout(() => {
  console.log("8: outer, delay 30");
  setTimeout(() => { console.log("10: inner, made by 8"); }, 5);
  setTimeout(() => { console.log("9: inner, made by 8, sooner"); }, 1);
}, 30);
