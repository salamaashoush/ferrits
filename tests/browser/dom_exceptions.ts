import { document, Event, EventTarget, HTMLInputElement, IntersectionObserver, MutationObserver } from "ferrits:dom";

let caught = false;
let cleaned = false;
try {
  document.querySelector("[");
} catch (error) {
  if (!(error instanceof Error)) throw new Error("browser exception is not an Error");
  if (error.name !== "SyntaxError") throw new Error("browser exception lost its name");
  if (error instanceof SyntaxError) throw new Error("DOMException was changed into SyntaxError");
  if (error.message.length === 0) throw new Error("browser exception lost its message");
  caught = true;
} finally {
  cleaned = true;
}
if (!caught || !cleaned) throw new Error("browser exception skipped catch or finally");

let checked = 0;
function expectError(body: () => void, name: string): string {
  checked++;
  try {
    body();
  } catch (error) {
    if (!(error instanceof Error)) throw new Error("browser exception is not an Error");
    if (error.name !== name) throw new Error(`expected ${name}, got ${error.name}`);
    return error.message;
  }
  throw new Error(`missing ${name} in check ${checked}`);
}

const invalid = "[" + "s".repeat(2048) + "\0[";
const message = expectError(() => { document.querySelector(invalid); }, "SyntaxError");
if (!message.includes(invalid)) throw new Error("browser error message was truncated or lost NUL");
expectError(() => { document.createElement("bad tag"); }, "InvalidCharacterError");
const input = HTMLInputElement.from(document.createElement("input"));
input.type = "file";
expectError(() => { input.value = "forbidden"; }, "InvalidStateError");
input.setCustomValidity("salama");
if (input.validationMessage !== "salama") throw new Error("generated error parameter was shadowed");

const observer = new MutationObserver(() => {});
let typed = false;
try { observer.observe(document.createElement("div"), {}); }
catch (error) { typed = error instanceof TypeError; }
observer[Symbol.dispose]();
if (!typed) throw new Error("browser TypeError lost its class");

for (let i = 0; i < 128; i++) {
  const captured = [document.createElement("div")];
  expectError(() => {
    new IntersectionObserver(() => { captured[0]!.setAttribute("data-salama", "unused"); }, { rootMargin: "invalid" });
  }, "SyntaxError");
}

const target = new EventTarget();
let nested = 0;
const listener = target.addEventListener("probe", () => {
  expectError(() => { document.querySelector("["); }, "SyntaxError");
  nested++;
});
target.dispatchEvent(new Event("probe"));
target.dispatchEvent(new Event("probe"));
target.removeEventListener("probe", listener);
if (nested !== 2) throw new Error("nested imports lost their error state");

async function rejectFromBrowser(): Promise<void> {
  const retained = ["released through coroutine cleanup"];
  try {
    document.querySelector("[");
  } finally {
    if (retained[0] !== "released through coroutine cleanup") throw new Error("lost capture");
  }
}
let rejected = false;
try { await rejectFromBrowser(); }
catch (error) { rejected = error instanceof Error && error.name === "SyntaxError"; }
if (!rejected) throw new Error("browser import did not reject the coroutine");
if (document.querySelector("#missing-exception-probe") !== null) throw new Error("nullable result changed");
if (document.createElement("div").tagName !== "DIV") throw new Error("success after throw failed");
console.log("dom exceptions: ok");
