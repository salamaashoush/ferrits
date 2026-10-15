// A callback whose body answers a counted value, a promise from an `async`
// body or a string, called where the slot reads nothing. The value is the
// caller's to let go: a listener, a timer, a loop the compiler writes and a
// function value assigned to a `void` type each dropped it on the floor. The
// adapter that lets it go keeps the body's identity, so taking a listener off
// by the same function still finds it.
const log: string[] = [];
const say = (s: string) => {
  log.push(s);
  return s + "!";
};

[1, 2].forEach(async (n) => {
  await 0;
  say(`each ${n}`);
});
new Map([["k", 1]]).forEach(async (v, k) => {
  await 0;
  say(`map ${k}=${v}`);
});
new Set(["s"]).forEach((v) => say(`set ${v}`));
[3, 4].map((n) => n * 2).forEach(async (n) => say(`fused ${n}`));

const g: (s: string) => void = say;
g("assigned");

const handler = async () => {
  await 0;
  say("listener");
};
const ac = new AbortController();
ac.signal.addEventListener("abort", handler);
ac.abort();

const target = new EventTarget();
target.addEventListener("ping", handler);
target.dispatchEvent(new Event("ping"));
target.removeEventListener("ping", handler);
target.dispatchEvent(new Event("ping"));

setTimeout(async () => {
  await 0;
  say("timer");
  console.log(log.join(" | "));
}, 5);
export {};
