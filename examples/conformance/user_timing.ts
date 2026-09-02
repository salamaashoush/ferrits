// bun-diverges: bun words an unset mark as "No mark named 'x' exists" where
// node says `The "x" performance mark has not been set`. Node is the reference
// the contract names and every other line here agrees.
//
// `performance`'s user timing: the marks a program puts down and the spans it
// measures between them.
//
// Nothing here prints a time, a time being different every run. What is
// printed is what has to be true of one, and the order the entries come back
// in, which is node's and is not the order they were made: `getEntries` sorts
// by `startTime`, so a measure comes out at its start mark's instant rather
// than where it was written.
//
// An entry is a type of its own rather than a plain object, so `console.log`
// of one is refused here where node writes `PerformanceMark { ... }`. Its four
// properties are what a program can ask, and they are printed one at a time.
import { performance as fromModule } from "node:perf_hooks";

performance.clearMarks();
performance.clearMeasures();

const first = performance.mark("first");
console.log("mark:", first.name, first.entryType, first.duration, first.startTime > 0);

const second = performance.mark("second");
const span = performance.measure("span", "first", "second");
console.log("measure:", span.name, span.entryType, span.startTime === first.startTime);
console.log("spans the two:", span.duration === second.startTime - first.startTime);

// Sorted by `startTime`, so the measure sits between the two marks it spans
// rather than after them.
console.log("entries:", performance.getEntries().map((e) => e.name + ":" + e.entryType).join(","));
console.log("byName:", performance.getEntriesByName("first").length);
console.log("byName and type:", performance.getEntriesByName("first", "measure").length);
console.log("byType:", performance.getEntriesByType("mark").length, performance.getEntriesByType("measure").length);

// The last mark of a name is the one a measure takes, which is node's answer
// where a name was marked twice.
performance.mark("twice");
const later = performance.mark("twice");
console.log("twice:", performance.getEntriesByName("twice").length);
console.log("takes the later:", performance.measure("fromTwice", "twice").startTime === later.startTime);

// One name, then all of them. Clearing a kind leaves the other alone.
performance.clearMarks("first");
console.log("after one:", performance.getEntriesByType("mark").map((e) => e.name).join(","));
performance.clearMarks();
console.log("after all:", performance.getEntriesByType("mark").length, performance.getEntriesByType("measure").length > 0);
performance.clearMeasures();
console.log("and the measures:", performance.getEntries().length);

// Neither end named spans the whole process, which is what a zero start says.
const whole = performance.measure("whole");
console.log("whole:", whole.startTime, whole.duration > 0);

// A mark that was never set is node's own error, and the name is what tells a
// program which it caught: there is one `Error` class here.
try {
  performance.measure("bad", "never-marked");
} catch (e) {
  console.log("unset:", (e as Error).name + ": " + (e as Error).message);
}

// The module member and the global are the same buffer, which is what node has.
performance.clearMeasures();
fromModule.mark("shared");
console.log("shared:", performance.getEntriesByName("shared").length);
