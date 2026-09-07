declare module "merged-parts" {
  import type { Reading } from "merged-parts";
  interface Label { text: string; }
  export interface Pair { head: Reading; tag: Label; }
}
