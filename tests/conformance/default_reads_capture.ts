// A parameter default that reads what the function captured.
//
// A default is evaluated inside the call, after the function has what it
// closed over, so `(io = pooled) => ...` reads `pooled` like any other use
// of it. A lifted body bound its parameters first and its captures second,
// and a default reading one of those found nothing bound.
export {};
function make(tag: string): { a(x?: string): string; b(x?: string): Promise<string>; c: (x?: string) => string } {
  const fallback = tag + "-default";
  function a(x: string = fallback): string {
    return x;
  }
  async function b(x: string = fallback): Promise<string> {
    await Promise.resolve();
    return x + "!";
  }
  const c = (x: string = fallback): string => x + "?";
  return { a, b, c };
}
const m = make("t");
console.log(m.a(), m.a("given"), m.c(), m.c("given"));
console.log(await m.b(), await m.b("given"));
function later(): string {
  function f(x: string = suffix()): string {
    return x;
  }
  function suffix(): string {
    return "s";
  }
  return f();
}
console.log(later());
