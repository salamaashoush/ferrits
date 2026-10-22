import { Ctx } from "./index.ts";
import { tag } from "./tag.ts";

const c = new Ctx();
tag(c);
console.log(c.get("user").toUpperCase());
