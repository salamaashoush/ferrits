import { shout } from "./b.ts";

export function greet(name: string): string {
  return `hello ${shout(name)}`;
}

// A live binding to `b`'s function, which nothing reads while this body runs.
export { shout };
