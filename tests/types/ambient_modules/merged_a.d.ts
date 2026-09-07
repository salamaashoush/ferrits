/// <reference path="./merged_b.d.ts" />
declare module "merged-parts" {
  interface Reading { value: number; }
  type Scaled = { reading: Reading; factor: number };
  export function first(): Reading;
}
