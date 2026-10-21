// Code node never loads: this file is reached only for its types.
import { quote } from "./format.ts";
export type Greeting = { to: string };
export const make = (proto: object): Greeting => Object.create(proto);
export class Request {
  header(key: string, value: string) {
    return quote(key, value);
  }
}
