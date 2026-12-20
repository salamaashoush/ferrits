// The DOM's objects a program makes rather than finds: constructors, the
// observers, the iterators, the stylesheets and the files.
//
// `dom.ts` is the value model; this is what stands on it. A constructor is
// the class's second one beside the handle it is otherwise made over, told
// apart by its first argument; an observer's callback is a listener under
// another name, fired with the entries through the room and the observer as
// a handle; a list the standard indexes is iterated over `item(i)` under
// `length`; a `Blob` is made from parts staged item by item.

import {
  Blob, CSSStyleRule, CSSStyleSheet, Comment, CustomEvent, DOMRect, DataTransfer, DocumentFragment,
  ErrorEvent, Event, EventTarget, File, IntersectionObserver, IntersectionObserverEntry, KeyboardEvent,
  MouseEvent, MutationObserver, MutationRecord, ProgressEvent, Range, ResizeObserver, ResizeObserverEntry,
  Text, document,
} from "ferrits:dom";

let failures = 0;

function check(name: string, got: string, want: string): void {
  const ok = got === want;
  if (!ok) failures++;
  console.log(`${ok ? "ok  " : "FAIL"}  ${name}${ok ? "" : `: ${got} != ${want}`}`);
}

const body = document.body!;

// An event of the program's own, made and dispatched: the listener sees
// what the dictionary said, and `CustomEvent.from` reads the same handle as
// the interface it was made under.
{
  const target = document.createElement("div");
  body.appendChild(target);
  const seen: string[] = [];
  const listener = target.addEventListener("ping", (e) => {
    seen.push(`${e.type} bubbles=${e.bubbles} cancelable=${e.cancelable} custom=${e.type === "ping"}`);
  });
  const ping = new Event("ping", { bubbles: true });
  check("dispatchEvent answers not cancelled", `${target.dispatchEvent(ping)}`, "true");
  check("the listener saw the event made here", seen.join(""), "ping bubbles=true cancelable=false custom=true");
  const custom = new CustomEvent("ping", { cancelable: true });
  custom.preventDefault();
  check("a CustomEvent is an Event", `${custom.type} ${custom.cancelable} ${custom.defaultPrevented}`, "ping true true");
  check("dispatching it answers cancelled", `${target.dispatchEvent(custom)}`, "false");
  check("a listener fired twice", `${seen.length}`, "2");
  const wrapped = CustomEvent.from(custom);
  check("from() keeps the handle", `${wrapped.type}`, "ping");
  target.removeEventListener("ping", listener);
  body.removeChild(target);
}

// The events with dictionaries of their own: a mouse event's coordinates, a
// key's name, an error's message, a progress's numbers.
{
  const mouse = new MouseEvent("click", { clientX: 12, clientY: 34, button: 1 });
  check("a MouseEvent's coordinates", `${mouse.clientX},${mouse.clientY} button=${mouse.button}`, "12,34 button=1");
  const key = new KeyboardEvent("keydown", { key: "a", code: "KeyA", ctrlKey: true });
  check("a KeyboardEvent's key", `${key.key} ${key.code} ${key.ctrlKey}`, "a KeyA true");
  const error = new ErrorEvent("error", { message: "boom", lineno: 7 });
  check("an ErrorEvent's message", `${error.message}:${error.lineno}`, "boom:7");
  const progress = new ProgressEvent("progress", { lengthComputable: true, loaded: 5, total: 10 });
  check("a ProgressEvent's numbers", `${progress.lengthComputable} ${progress.loaded}/${progress.total}`, "true 5/10");
  // Not a `Touch`, whose dictionary has two required members and would be
  // the check for one: Gecko exposes the interface on a desktop only where
  // there is a touchscreen, so the construction is a `ReferenceError` naming
  // it in a Firefox here and an object in Chrome. `DataTransfer`'s items and
  // the observers below are the required members this holds instead.
}

// An EventTarget of the program's own, with nothing under it but listeners.
{
  const bus = new EventTarget();
  let heard = "";
  bus.addEventListener("note", (e) => { heard = e.type; }, true);
  bus.dispatchEvent(new Event("note"));
  check("an EventTarget made here dispatches", heard, "note");
}

// Nodes made by constructor rather than by the document, and the geometry
// with every argument optional.
{
  const t = new Text("made");
  const c = new Comment("aside");
  const frag = new DocumentFragment();
  frag.append(t, c);
  check("a Text and a Comment in a fragment", `${frag.childNodes.length} ${t.data} ${c.data}`, "2 made aside");
  const empty = new Text();
  check("a Text with no data", `[${empty.data}]`, "[]");
  const r = new DOMRect(1, 2, 3, 4);
  check("a DOMRect", `${r.x},${r.y} ${r.width}x${r.height} right=${r.right}`, "1,2 3x4 right=4");
  const origin = new DOMRect();
  check("a DOMRect with nothing", `${origin.x},${origin.y} ${origin.width}x${origin.height}`, "0,0 0x0");
  const partial = new DOMRect(5, 6);
  check("a DOMRect with two", `${partial.x},${partial.y} ${partial.width}`, "5,6 0");
  const range = new Range();
  range.selectNodeContents(body);
  check("a Range", `${range.collapsed}`, "false");
}

// A list the standard indexes is iterable here, over `item(i)` under
// `length`: `for..of` and spread both walk it.
{
  const list = document.createElement("ul");
  for (const word of ["one", "two", "three"]) {
    const li = document.createElement("li");
    li.textContent = word;
    li.classList.add(word, "item");
    list.appendChild(li);
  }
  body.appendChild(list);
  const texts: string[] = [];
  for (const n of list.childNodes) texts.push(`${n.textContent}`);
  check("for..of over childNodes", texts.join(" "), "one two three");
  check("spread over children", [...list.children].map((e) => e.tagName).join(","), "LI,LI,LI");
  check("for..of over a DOMTokenList", [...list.firstElementChild!.classList].join("+"), "one+item");
  check("spread over a query's NodeList", `${[...document.querySelectorAll("ul li")].length}`, "3");
  body.removeChild(list);
}

// The stylesheets: one from a `<style>`, read back rule by rule, and one
// made here and filled with `replaceSync`.
{
  const style = document.createElement("style");
  style.textContent = "p.made { color: rgb(1, 2, 3); }";
  document.head!.appendChild(style);
  const sheet = CSSStyleSheet.from(style.sheet!);
  check("a style element has a sheet", `${sheet.cssRules.length}`, "1");
  const rule = CSSStyleRule.from(sheet.cssRules.item(0)!);
  check("the rule's selector and style", `${rule.selectorText} ${rule.style.getPropertyValue("color")}`, "p.made rgb(1, 2, 3)");
  sheet.insertRule("p.other { margin: 0px; }", 1);
  check("insertRule grows it", `${sheet.cssRules.length} ${[...sheet.cssRules].length}`, "2 2");
  sheet.deleteRule(0);
  check("deleteRule shrinks it", `${sheet.cssRules.length}`, "1");
  check("the document lists it", `${document.styleSheets.length >= 1} ${[...document.styleSheets].length === document.styleSheets.length}`, "true true");
  const own = new CSSStyleSheet();
  own.replaceSync("div { padding: 1px; } span { padding: 2px; }");
  check("a constructed sheet holds its rules", `${own.cssRules.length} ${own.cssRules.item(1)!.cssText}`, "2 span { padding: 2px; }");
  document.head!.removeChild(style);
}

// A Blob from staged parts, a File over it, and a FileList reached through
// a DataTransfer, which is how a page hands a program files it did not
// drop: `text()` is the page's promise, settled a turn later.
{
  const blob = new Blob(["hello", " ", "world"], { type: "text/plain" });
  check("a Blob's size and type", `${blob.size} ${blob.type}`, "11 text/plain");
  check("a Blob's text", await blob.text(), "hello world");
  const sliced = blob.slice(6);
  check("a slice", `${sliced.size} ${await sliced.text()}`, "5 world");
  const file = new File(["abc", blob], "note.txt", { type: "text/plain", lastModified: 1000 });
  check("a File's name, size and time", `${file.name} ${file.size} ${file.lastModified}`, "note.txt 14 1000");
  const dt = new DataTransfer();
  dt.items.add(file);
  dt.items.add("plain text", "text/plain");
  const files = dt.files!;
  check("a DataTransfer's files", `${files.length} ${files.item(0)!.name} ${dt.items.length}`, "1 note.txt 2");
  const names: string[] = [];
  for (const f of files) names.push(f.name);
  check("for..of over a FileList", names.join(","), "note.txt");
  // `DataTransferItemList` is `list[i]` in the standard and has no `item(i)`
  // at all, so what a program here walks is the iterator over it.
  const items = [...dt.items];
  check("spread over a DataTransferItemList", `${items.length} ${items[0]!.kind} ${items[1]!.kind}`, "2 file string");
  check("an item as a file", `${items[0]!.getAsFile()!.name}`, "note.txt");
  const input = document.createElement("input");
  input.type = "file";
  check("an input's files start empty", `${input.files!.length}`, "0");
}

// A ResizeObserver, whose callback is the rendering step's: the box is
// resized here, and the entry arrives with the new size.
{
  const box = document.createElement("div");
  box.style.setProperty("width", "40px");
  box.style.setProperty("height", "10px");
  body.appendChild(box);
  const sizes: string[] = [];
  let seen = 0;
  const settled = new Promise<void>((done) => {
    const ro = new ResizeObserver((entries: ResizeObserverEntry[], observer: ResizeObserver) => {
      for (const e of entries) sizes.push(`${e.contentRect.width}x${e.contentRect.height}`);
      seen += entries.length;
      observer.disconnect();
      done();
    });
    ro.observe(box);
  });
  await settled;
  check("a ResizeObserver fires with the box's size", `${seen} ${sizes.join(",")}`, "1 40x10");
  body.removeChild(box);
}

// A MutationObserver, whose callback is a microtask of the page's, so it
// arrives as a turn of the program's after the mutation.
{
  const host = document.createElement("div");
  body.appendChild(host);
  const kinds: string[] = [];
  const settled = new Promise<void>((done) => {
    const mo = new MutationObserver((records: MutationRecord[], observer: MutationObserver) => {
      for (const r of records) kinds.push(`${r.type}:${r.addedNodes.length}:${r.attributeName ?? "-"}`);
      observer.disconnect();
      done();
    });
    mo.observe(host, { childList: true, attributes: true });
  });
  host.appendChild(document.createElement("span"));
  host.setAttribute("data-x", "1");
  await settled;
  check("a MutationObserver reports both", kinds.join(" "), "childList:1:- attributes:0:data-x");
  const mo2 = new MutationObserver(() => {});
  mo2.observe(host, { childList: true });
  host.appendChild(document.createElement("b"));
  check("takeRecords answers what has not been delivered", `${mo2.takeRecords().length}`, "1");
  mo2.disconnect();
  body.removeChild(host);
}

// An IntersectionObserver, whose root is the viewport grown by the margin:
// the page this runs in prints what the program writes, so by here the box
// is below the fold, and a margin that reaches it is what makes the answer
// the program's rather than the window's height.
{
  const box = document.createElement("div");
  box.style.setProperty("width", "10px");
  box.style.setProperty("height", "10px");
  body.appendChild(box);
  const seen = await new Promise<string>((done) => {
    const io = new IntersectionObserver((entries: IntersectionObserverEntry[], observer: IntersectionObserver) => {
      done(`${entries.length} ${entries[0]!.isIntersecting} ${entries[0]!.intersectionRatio}`);
      observer.disconnect();
    }, { rootMargin: "10000px" });
    io.observe(box);
  });
  check("an IntersectionObserver sees the box", seen, "1 true 1");
  const away = document.createElement("div");
  body.appendChild(away);
  const missed = await new Promise<string>((done) => {
    const io = new IntersectionObserver((entries: IntersectionObserverEntry[], observer: IntersectionObserver) => {
      done(`${entries.length} ${entries[0]!.isIntersecting}`);
      observer.disconnect();
    }, { rootMargin: "0px" });
    io.observe(away);
  });
  check("and reports one it does not", missed, "1 false");
  body.removeChild(box);
  body.removeChild(away);
}

console.log(failures === 0 ? "\ndom make: ok" : `\ndom make: ${failures} failed`);
if (failures > 0) process.exit(1);
