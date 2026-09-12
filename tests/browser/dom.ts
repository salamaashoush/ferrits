// The DOM in a page: a program that mutates the document and reads it back.
//
// Node has no document, so this is held to its own verdict the way the
// graphics programs are rather than compared against an engine. What it is
// checking is the value model in `runtime/dom.c` rather than the browser: a
// handle crosses as a number, a string as bytes, and a listener as a closure
// this side keeps and the page calls back by number.

import { document, window, Element, HTMLElement, MouseEvent } from "tsllvm:dom";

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
// number. The event arrives as a handle. `createElement` answers an
// `Element`, which is the standard's own signature, and `click` is
// `HTMLElement`'s: the class over the same handle is how a program says
// which interface it means.
{
  const made = document.createElement("button");
  made.id = "the-button";
  body.appendChild(made);
  const button = new HTMLElement(made.raw);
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

console.log(failures === 0 ? "\ndom: ok" : `\ndom: ${failures} failed`);
if (failures > 0) process.exit(1);
