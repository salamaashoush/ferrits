// `bun:sqlite` is bun's own module and this compiler does not have it. That
// costs nothing: the branch importing this file is dead on any target that is
// not bun, so the loader never reaches this line.
import { Database } from "bun:sqlite";

export function label(): string {
  return new Database(":memory:") === null ? "" : "bun";
}
