export interface Shape { readonly _tag: string; area(): number; describe(): string }
export const ShapeProto = {
  kind: "shape",
  describe(this: Shape) { return `${this._tag}:${this.area()}` },
}
export const NoneProto = { _tag: "None", toString() { return "None()" } }
