// tsllvm-refuses: expected `unknown`, found
//
// A JSON value is a sum holding an array of itself, so whether an array of
// one goes into `unknown` asks the same question of its own members again.
// Asked without an assumption that question never came back, and Hono's
// `JSONValue` overflowed the compiler's stack. Holding an array of a sum as
// `unknown` is not built either way, so the answer is this refusal.
type JSONValue = string | number | boolean | null | JSONValue[] | { [key: string]: JSONValue };

const xs: JSONValue[] = [1, "a", [true, null], { k: [2] }];
const u: unknown = xs;
console.log(JSON.stringify(u));
console.log(Array.isArray(u), typeof u);
