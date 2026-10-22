export interface VarMap {}
interface Setter {
  <K extends keyof VarMap>(key: K, value: VarMap[K]): void;
}
interface Getter {
  <K extends keyof VarMap>(key: K): VarMap[K];
}
export class Ctx {
  #vars = new Map<unknown, unknown>();
  set: Setter = (key, value) => {
    this.#vars.set(key, value);
  };
  get: Getter = (key) => this.#vars.get(key) as never;
}
