import { greet } from "./a.ts";

export function shout(name: string): string {
  return name.toUpperCase();
}

export function twice(name: string): string {
  return `${greet(name)}, ${greet(name)}`;
}

export { greet };
