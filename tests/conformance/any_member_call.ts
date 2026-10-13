// A call through `(x as any).m()` reaches a member `x`'s own type does not
// declare. The classes `x` can be are all in the program, so the one that
// has `m` is found while compiling and the assertion is the downcast to it.
interface Router<T> {
  name: string;
  add(method: string, handler: T): void;
  match(method: string, path: string): [T[], string[]];
}

function match<R extends Router<T>, T>(this: R, method: string, path: string): [T[], string[]] {
  const table: Record<string, T[]> = (this as any).build();
  const found = ((method, path) => {
    return [table[method] ?? [], [path]];
  }) as Router<T>["match"];
  this.match = found;
  return found(method, path);
}

class Table<T> implements Router<T> {
  name = "table";
  #routes: Record<string, T[]> = {};
  built = 0;
  add(method: string, handler: T): void {
    (this.#routes[method] ||= []).push(handler);
  }
  match: typeof match<Router<T>, T> = match;
  protected build(): Record<string, T[]> {
    this.built++;
    return this.#routes;
  }
}

const router = new Table<number>();
router.add("GET", 1);
router.add("GET", 2);
console.log(router.match("GET", "/a"));
console.log(router.match("GET", "/b"));
console.log(router.match("POST", "/c"));
console.log(router.built);

interface Named {
  name: string;
}
class Secret implements Named {
  name = "s";
  protected reveal(): number {
    return 42;
  }
}
function reveal(from: Named): number {
  return (from as any).reveal();
}
console.log(reveal(new Secret()));

// An interface read as the class behind it is the same object.
const behind: Named = new Secret();
const same = behind as Secret;
console.log(same === behind, same.name);
