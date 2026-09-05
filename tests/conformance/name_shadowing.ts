// A name this compiler gives a type of its own, declared by the program.
//
// The declaration wins it, which is the rule TypeScript follows: inside a
// module a `class Response` is that class and the global is out of reach. Both
// halves of this compiler have to agree about it, the type annotation and the
// `new`, because they are written by hand and used to read the builtin first;
// that made every name here unusable as a name of one's own.
//
// A module rather than a script, because a top-level declaration in a script
// *is* the global and `tsc` calls that a duplicate rather than a shadow.

class Response {
  code = 7;
  // And a member whose name a builtin type also has, which is the same
  // question one level down.
  get length(): number {
    return 1;
  }
}

function answer(r: Response): number {
  return r.code + r.length;
}

type Event = { kind: string };

function kindOf(e: Event): string {
  return e.kind;
}

class Blob {
  parts: string[] = [];
  add(s: string): void {
    this.parts.push(s);
  }
  get size(): number {
    return this.parts.length;
  }
}

const own = new Blob();
own.add("a");
own.add("b");

interface Headers {
  via: string;
}

function routed(h: Headers): string {
  return h.via;
}

console.log(answer(new Response()), kindOf({ kind: "own" }));
console.log(own.size, own.parts.join("-"), routed({ via: "proxy" }));

// A type parameter shadows the same way, which is what `T` means inside the
// declaration that named it.
function first<Event>(items: Event[], fallback: Event): Event {
  return items.length > 0 ? items[0]! : fallback;
}

console.log(first<number>([4, 5], 0), first<string>([], "none"));
export {};
