// A module reached only through `export type` is erased before the program
// runs, so its bodies are neither typed nor built: `Object.create` of an
// object is refused by name and nothing here ever runs it.
import { greet, type Greeting } from "./index.ts";
const g: Greeting = { to: "salama" };
console.log(greet(g.to), greet("ashoush"));
