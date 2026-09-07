namespace Model {
  export interface Row { name: string; count: number; }
  export type Label = string;
  export namespace Inner {
    export type Total = number;
  }
}
namespace Model {
  export interface Extra { enabled: boolean; }
}
namespace Deep.Types {
  export type Value = number;
}
namespace Empty {}
namespace AmbientMembers {
  export declare const external: string;
  export declare function operation(): void;
  export declare class External { value: string; }
}
const row: Model.Row = { name: "row", count: 3 };
const label: Model.Label = "label";
const total: Model.Inner.Total = 7;
const extra: Model.Extra = { enabled: true };
const deep: Deep.Types.Value = 9;
console.log(row.name, row.count, label, total, extra.enabled, deep);
export {};
