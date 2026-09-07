/// <reference path="./global.d.ts" />
declare module "ambient-numbers" {
  interface Entry { value: number; }
  type Box<T> = { item: T };
}
declare module "ambient-strings" {
  interface Entry { value: string; }
}
declare module "ambient-facade" {
  import type { Entry } from "ambient-numbers";
  export type { Box } from "ambient-numbers";
  export interface Record extends AmbientLabel { entry: Entry; }
}
declare module "ambient-unused" {
  import type { Unavailable } from "ambient-not-installed";
  export interface NeverUsed { value: Unavailable; }
}
