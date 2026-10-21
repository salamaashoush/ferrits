// A tuple spread into a method's arguments is its elements, one each.
interface Make {
  (data: string, status?: number, headers?: Record<string, string>): string;
  (data: string, init?: { status: number }): string;
}
class Ctx {
  #make(data: string, arg?: number | { status: number }, headers?: Record<string, string>): string {
    const status = typeof arg === "number" ? arg : (arg?.status ?? 200);
    return `${data}:${status}:${headers ? Object.keys(headers).join(",") : "-"}`;
  }
  make: Make = (...args) => this.#make(...(args as Parameters<Make>));
}
const c = new Ctx();
console.log(c.make("a"), c.make("b", 404), c.make("c", { status: 201 }), c.make("d", 500, { x: "1" }));
export {};
