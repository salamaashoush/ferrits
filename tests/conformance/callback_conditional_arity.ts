// A callback chosen by a conditional between a function taking an argument
// and one taking none is called with the argument either way.

type Callback = (error?: Error | null) => void;
const nop = (): void => {};
function inner(cb: Callback | undefined): void {
  const callback: Callback = cb == null || typeof cb !== "function" ? nop : cb;
  callback(new Error("direct"));
}
inner((err) => console.log("a", err?.message));
function inner2(cb: Callback): void { cb(new Error("plain")); }
inner2((err) => console.log("b", err?.message));
const c: Callback = (err) => console.log("c", err?.message);
c(new Error("var"));
const pick: Callback = Math.random() < 2 ? c : nop;
pick(new Error("picked"));
