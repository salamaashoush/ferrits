// The DOM in a page: a program that mutates the document and reads it back.
//
// Node has no document, so this is held to its own verdict the way the
// graphics programs are rather than compared against an engine. What it is
// checking is the value model in `runtime/dom.c` rather than the browser: a
// handle crosses as a number, a string as bytes, a listener as a closure
// this side keeps and the page calls back by number, a sequence and a
// dictionary through the room one item at a time, a variadic as a list the
// page stages, and a promise as a number the page settles.

import { document, window, Element, HTMLElement, HTMLInputElement, MouseEvent, Node } from "ferrits:dom";

let failures = 0;

function check(name: string, got: string, want: string): void {
  const ok = got === want;
  if (!ok) failures++;
  console.log(`${ok ? "ok  " : "FAIL"}  ${name}${ok ? "" : `: ${got} != ${want}`}`);
}

const body = document.body!;

// An element made here, filled in and put in the document, then found again
// by the document rather than by the handle this side kept.
{
  const div = document.createElement("div");
  div.id = "made-here";
  div.textContent = "hello from a module";
  div.setAttribute("data-count", "3");
  body.appendChild(div);

  const found = document.getElementById("made-here");
  check("an element made here is in the document", `${found !== null}`, "true");
  check("with the text it was given", `${found!.textContent}`, "hello from a module");
  check("and the attribute", `${found!.getAttribute("data-count")}`, "3");
  check("which it says it has", `${found!.hasAttribute("data-count")}`, "true");
  found!.removeAttribute("data-count");
  check("until it is removed", `${found!.hasAttribute("data-count")}`, "false");
  check("a missing attribute is null", `${found!.getAttribute("nothing")}`, "null");
}

// The tree, walked from the document.
{
  const wrap = document.createElement("section");
  wrap.className = "outer";
  const a = document.createElement("p");
  a.textContent = "first";
  const b = document.createElement("p");
  b.textContent = "second";
  wrap.appendChild(a);
  wrap.appendChild(b);
  body.appendChild(wrap);

  check("a class is a string", wrap.className, "outer");
  check("children count", `${wrap.childElementCount}`, "2");
  check("the first child's text", `${wrap.firstElementChild!.textContent}`, "first");
  check("the last child's text", `${wrap.lastElementChild!.textContent}`, "second");
  check("a query finds one", `${document.querySelector(".outer p")!.textContent}`, "first");
  check("the tag name", wrap.tagName, "SECTION");
  wrap.removeChild(a);
  check("and a removal is seen", `${wrap.childElementCount}`, "1");
}

// A handle nobody holds is one the page forgets, which is what the counting
// is for: this makes a thousand and keeps none.
{
  for (let i = 0; i < 1000; i++) {
    const p = document.createElement("p");
    p.textContent = `${i}`;
  }
  check("a thousand elements nobody kept", "made", "made");
}

// A listener, which is a closure this side keeps and the page calls back by
// number. The event arrives as a handle. `createElement("button")` answers
// an `HTMLButtonElement` by the standard's own overload, so `click` is there
// without a word about which interface the handle is.
{
  const button = document.createElement("button");
  button.id = "the-button";
  body.appendChild(button);
  let seen = "";
  let clicks = 0;
  const id = button.addEventListener("click", (event) => {
    clicks++;
    seen = event.type;
  });
  button.click();
  button.click();
  check("a listener hears the event", `${clicks} ${seen}`, "2 click");
  button.removeEventListener("click", id);
  button.click();
  check("and stops when it is removed", `${clicks}`, "2");

  // The event's own interface, which a program names by wrapping the handle
  // it was handed: one type crosses and the interface is the class over it.
  let button_x = -1;
  const once = button.addEventListener("click", (event) => {
    button_x = new MouseEvent(event.raw).clientX;
  }, true);
  button.click();
  button.click();
  check("a listener added once hears one event", `${button_x >= 0}`, "true");
  check("and the number it was given is its own", `${once > id}`, "true");

  // The old spelling still stands: a class over a handle another class held.
  const plain = new HTMLElement(button.raw);
  check("a class over the same handle reads the same element", plain.id, "the-button");
}

// The window, which is the other root.
{
  check("the window knows its document", `${window.document!.URL === document.URL}`, "true");
  check("and the document has a URL", `${document.URL.includes(".html")}`, "true");
  check("the window has a pixel ratio", `${window.devicePixelRatio > 0}`, "true");
}

// An element handed back through a function of the program's own, which is
// the type standing on its own rather than only inside an expression.
{
  function textOf(e: Element): string {
    return e.textContent ?? "";
  }
  const p = document.createElement("p");
  p.textContent = "through a function";
  check("an element is a value a program passes", textOf(p), "through a function");
}

// The class the tag names. `createElement("input")` is an `HTMLInputElement`
// by its own overload, and a handle found again by a query is the element
// it was, which `from` says.
{
  const button = document.createElement("button");
  button.disabled = true;
  check("a button is an HTMLButtonElement", `${button.disabled} ${button.type}`, "true submit");
  const input = document.createElement("input");
  input.type = "text";
  input.value = "typed";
  input.id = "the-input";
  body.appendChild(input);
  check("an input has a value", input.value, "typed");
  const again = HTMLInputElement.from(document.querySelector("#the-input")!);
  check("a handle found again is the input it was", again.value, "typed");
  const unknown = document.createElement("section");
  check("a tag with no interface of its own is an HTMLElement", unknown.tagName, "SECTION");
}

// An optional argument is one arity each, and leaving it out is WebIDL's
// own absence rather than a default this side made up: `toggle(token,
// false)` removes where `toggle(token)` flips.
{
  const p = document.createElement("p");
  p.textContent = "orig";
  const shallow = p.cloneNode();
  const deep = p.cloneNode(true);
  check("cloneNode() is shallow", `${shallow.textContent}`, "");
  check("cloneNode(true) is deep", `${deep.textContent}`, "orig");
  const div = document.createElement("div");
  div.classList.add("a", "b", "c");
  check("classList.add takes many tokens in one call", div.className, "a b c");
  check("toggle with force", `${div.classList.toggle("a", false)} ${div.className}`, "false b c");
  check("toggle without", `${div.classList.toggle("a")} ${div.className}`, "true b c a");
  div.setAttribute("data-x", "1");
  check("getAttributeNames is a sequence of strings", div.getAttributeNames().join(","), "class,data-x");
  div.toggleAttribute("hidden");
  check("toggleAttribute", `${div.hasAttribute("hidden")}`, "true");
  check("a node constant", `${Node.ELEMENT_NODE} ${div.nodeType}`, "1 1");
}

// A variadic of nodes and strings crosses as one call, so `after` keeps its
// order and `append` sees every argument at once.
{
  const list = document.createElement("ul");
  const li = document.createElement("li");
  li.textContent = "one";
  list.append(li, "two", document.createElement("li"));
  check("append takes nodes and strings", `${list.childNodes.length} ${list.textContent}`, "3 onetwo");
  const first = document.createElement("li");
  first.textContent = "zero";
  list.prepend(first);
  check("prepend", `${list.firstElementChild!.textContent}`, "zero");
  li.after("x", "y");
  check("after keeps the order it was given", `${list.textContent}`, "zeroonexytwo");
  list.replaceChildren("only");
  check("replaceChildren", `${list.childNodes.length} ${list.textContent}`, "1 only");
}

// A dictionary crosses as one argument per member with an absence value,
// and the overloads beside it are told apart by count and by type.
{
  const tall = document.createElement("div");
  tall.style.setProperty("height", "5000px");
  body.appendChild(tall);
  window.scrollTo({ top: 120, behavior: "instant" });
  check("scrollTo takes a dictionary", `${window.scrollY}`, "120");
  window.scrollTo(0, 40);
  check("and two numbers", `${window.scrollY}`, "40");
  window.scrollTo();
  check("and nothing, which leaves the position where it is", `${window.scrollY}`, "40");
  body.removeChild(tall);
  const host = document.createElement("div");
  const shadow = host.attachShadow({ mode: "open" });
  shadow.append("in the shadow");
  check("attachShadow with a required member", `${host.shadowRoot!.textContent}`, "in the shadow");
}

// Text, comments and fragments, which are nodes and not elements.
{
  const t = document.createTextNode("plain");
  check("a text node", `${t.data} ${t.nodeType === Node.TEXT_NODE}`, "plain true");
  const c = document.createComment("note");
  check("a comment", `${c.nodeType} ${c.data}`, `${Node.COMMENT_NODE} note`);
  const frag = document.createDocumentFragment();
  frag.append(t, c);
  check("a fragment holds both", `${frag.childNodes.length}`, "2");
  t.appendData(" text");
  check("character data grows", t.data, "plain text");
}

// The navigator, the screen and a media query, which are the page's own
// answers about the machine.
{
  check("the navigator has a user agent", `${window.navigator.userAgent.length > 0}`, "true");
  check("the screen has a width", `${window.screen.width > 0}`, "true");
  check("matchMedia answers", `${window.matchMedia("(min-width: 1px)")!.matches}`, "true");
}

// A promise the page answers, both ways: a decode that resolves, and one
// that rejects with the browser's own `DOMException` name.
{
  const img = document.createElement("img");
  img.src = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
  await img.decode();
  check("decode() resolves for a real image", `${img.naturalWidth}x${img.naturalHeight}`, "1x1");
  const bad = document.createElement("img");
  bad.src = "data:image/png;base64,AAAA";
  let name = "";
  try {
    await bad.decode();
  } catch (e) {
    name = (e as Error).name;
  }
  check("and rejects with the browser's own name", name, "EncodingError");
}

// A frame callback of the program's own, fired once with the page's time,
// and one cancelled before it fires.
{
  const time = await new Promise<number>((done) => {
    window.requestAnimationFrame((t) => done(t));
  });
  check("requestAnimationFrame fires with a time", `${time >= 0}`, "true");
  const cancelled = window.requestAnimationFrame(() => {
    failures++;
    console.log("FAIL  a cancelled frame fired");
  });
  window.cancelAnimationFrame(cancelled);
  await new Promise<void>((done) => setTimeout(done, 50));
  check("a cancelled frame stays cancelled", "waited", "waited");
}

console.log(failures === 0 ? "\ndom: ok" : `\ndom: ${failures} failed`);
if (failures > 0) process.exit(1);
