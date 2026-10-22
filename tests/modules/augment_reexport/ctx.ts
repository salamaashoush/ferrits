export interface VarMap {}
export class Ctx {
  vars: Record<string, unknown> = {};
  set<K extends keyof VarMap>(key: K, value: VarMap[K]): void { this.vars[key as string] = value; }
  get<K extends keyof VarMap>(key: K): VarMap[K] { return this.vars[key as string] as VarMap[K]; }
}
