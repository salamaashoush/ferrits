import { Emitter, made } from "./emitter.ts";
import * as events from "./emitter.ts";

Emitter.defaultMaxListeners = 3;
const a = new Emitter<string>();
const b = new events.Emitter<boolean>();
console.log(a.max, b.max, Emitter.made, events.Emitter.made, made());
console.log(a instanceof Emitter, b instanceof events.Emitter);
