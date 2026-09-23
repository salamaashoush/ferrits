// Links after a `?.`. The chain stops at the first nullish link and the whole
// of it answers `undefined`; a link past that point is typed as it is where
// it runs, on the value that is there. Every link after the first used to be
// refused as "may be null", and a call in the middle of a chain answered
// `undefined` for itself rather than stopping the rest.

interface Node {
  name: string;
  child?: Node;
  tags: string[];
  count(): number;
}

function node(name: string, child?: Node): Node {
  return { name, child, tags: [name, name.toUpperCase()], count: () => name.length };
}

let calls = 0;
function touched(s: string): string {
  calls++;
  return s;
}

function show(n: Node | undefined, s: string | undefined): void {
  console.log(
    n?.name.length,
    n?.tags[1],
    n?.tags.map((t) => t.length).join("+"),
    n?.count().toFixed(1),
    n?.child?.name.toUpperCase(),
    s?.split("@")[0],
    s?.toUpperCase().length,
    s?.slice(touched("1").length).at(0),
  );
}

show(node("root", node("leaf")), "a@b");
show(node("alone"), "xyz");
show(undefined, undefined);
console.log("calls", calls);
