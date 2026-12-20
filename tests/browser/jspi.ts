// The three nested pumps in a page, which is what JSPI is for.
//
// `Promise.any`, `Promise.allSettled` and a task group's join wait inside a
// call rather than at an `await`: natively the loop is pumped until the
// promise settles, and in a page that pump exits 13 the moment nothing is
// left to run, since a response, a frame or a timer is the page's to
// deliver. Under JavaScript Promise Integration the page suspends the
// module at that point and resumes it when it has delivered something, so
// these three settle exactly as they do natively. Chrome has it; Firefox
// under the preference the runner sets; a browser without it exits 13 with
// the sentence saying so.

let failures = 0;

function check(name: string, got: string, want: string): void {
  const ok = got === want;
  if (!ok) failures++;
  console.log(`${ok ? "ok  " : "FAIL"}  ${name}${ok ? "" : `: ${got} != ${want}`}`);
}

// A timer only the page's scheduler can fire, waited for inside `any`.
const timer = await Promise.any([new Promise<string>((done) => setTimeout(() => done("timer"), 30))]);
check("Promise.any waits for a timer inside the call", timer, "timer");

// A response only the page's own fetch can deliver.
const status = await Promise.any([fetch("ferrits.js").then((r) => `${r.status}`)]);
check("and for a response", status, "200");

// `allSettled` is the other pump, and its answer carries the outcome.
const settled = await Promise.allSettled([
  new Promise<string>((done) => setTimeout(() => done("late"), 20)),
  Promise.reject(new Error("no")),
]);
check("allSettled waits for the late one and keeps the rejection", settled.map((s) => s.status).join(","), "fulfilled,rejected");

// A pump inside a timer callback, which is a turn the page started rather
// than the top level, and a second one after the first has resumed.
const inner = await new Promise<string>((done) => {
  setTimeout(async () => {
    const first = await Promise.any([new Promise<string>((r) => setTimeout(() => r("one"), 10))]);
    const second = await Promise.any([new Promise<string>((r) => setTimeout(() => r("two"), 10))]);
    done(`${first} ${second}`);
  }, 5);
});
check("a pump inside a turn, twice over", inner, "one two");

// Two pumps suspended at once, which one shadow stack cannot hold: the
// inner one is a turn's, started while the outer is waiting for a timer it
// will outlive, so the page gives it a stack of its own. Between the two,
// the outer resumes and runs work that puts the C runtime on the stack
// below its own suspension point, which is where the inner one's frames
// would be on a shared stack.
let under = "";
setTimeout(async () => {
  under = await Promise.any([new Promise<string>((r) => setTimeout(() => r("under"), 120))]);
}, 10);
let deep = "";
for (let i = 0; i < 6; i++) {
  const at = await Promise.any([new Promise<number>((r) => setTimeout(() => r(i), 20))]);
  deep = new Date(Date.UTC(2026, 8, 12)).toLocaleString("en-GB", { timeZone: "UTC" }) + `#${at}`;
}
check("a pump resumed under another one's", deep, "12/09/2026, 00:00:00#5");
await new Promise<void>((d) => setTimeout(d, 60));
check("and the one suspended under it answers", under, "under");

console.log(failures === 0 ? "\njspi: ok" : `\njspi: ${failures} failed`);
if (failures > 0) process.exit(1);
