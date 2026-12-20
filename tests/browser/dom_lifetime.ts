import { document, Event, EventTarget, MutationObserver, MutationRecord } from "ferrits:dom";

let failures = 0;
function check(name: string, ok: boolean): void {
  if (!ok) failures++;
  console.log(`${ok ? "ok" : "FAIL"}  ${name}`);
}

const target = new EventTarget();
let listener = 0;
let alive = false;
function attach(text: string): void {
  const captured = [text];
  listener = target.addEventListener("ping", () => {
    target.removeEventListener("ping", listener);
    alive = captured[0] === "alive after removal";
  });
}
attach("alive after removal");
target.dispatchEvent(new Event("ping"));
check("a self-removing callback retains its captures", alive);

let calls = 0;
target.addEventListener("once", () => {
  calls++;
  target.dispatchEvent(new Event("once"));
}, true);
target.dispatchEvent(new Event("once"));
check("a once registration is removed before recursive dispatch", calls === 1);

let afterThrow = false;
const throwing = target.addEventListener("throws", () => { throw new Error("listener failure"); });
const following = target.addEventListener("throws", () => { afterThrow = true; });
target.dispatchEvent(new Event("throws"));
check("dispatch continues after a synchronous listener throws", afterThrow);
target.removeEventListener("throws", throwing);
target.removeEventListener("throws", following);

let retainedCalls = 0;
const retained: number[] = [];
for (let i = 0; i < 128; i++) {
  retained.push(target.addEventListener("retained", () => { retainedCalls++; }));
}
for (let i = 0; i < retained.length; i += 2) target.removeEventListener("retained", retained[i]!);
const retainedEvent = new Event("retained");
for (let i = 0; i < 20000; i++) {
  const id = target.addEventListener("retained", () => { retainedCalls++; });
  target.removeEventListener("retained", retained[0]!);
  target.dispatchEvent(retainedEvent);
  if (retainedCalls !== 65) throw new Error("a stale ID removed an active callback");
  retainedCalls = 0;
  target.removeEventListener("retained", id);
}
for (let i = 0; i < 128; i++) {
  retained.push(target.addEventListener("retained", () => { retainedCalls++; }));
}
target.dispatchEvent(new Event("retained"));
check("registry growth and churn preserve active callbacks", retainedCalls === 192);
for (const id of retained) target.removeEventListener("retained", id);

const box = document.createElement("div");
const observed = await new Promise<boolean>((done) => {
  const captured = ["alive after disposal"];
  const observer = new MutationObserver((_records: MutationRecord[], self: MutationObserver) => {
    self[Symbol.dispose]();
    done(captured[0] === "alive after disposal");
  });
  observer.observe(box, { attributes: true });
  box.setAttribute("data-test", "one");
});
check("a disposing observer retains the running callback", observed);

let disposedCalled = false;
{
  using observer = new MutationObserver(() => { disposedCalled = true; });
  observer.observe(box, { attributes: true });
  box.setAttribute("data-test", "two");
}
await new Promise<void>((done) => setTimeout(done, 20));
check("using disconnects an observer before its queued delivery", !disposedCalled);

console.log(failures === 0 ? "dom lifetime: ok" : "dom lifetime: FAIL");
if (failures) process.exit(1);
