// The declaring half of `t_predicate_ns.ts`.
export interface None {
  readonly _tag: "None";
}

export interface Some {
  readonly _tag: "Some";
  readonly value: number;
}

export type Option = None | Some;

export const isSome = (o: Option): o is Some => o._tag === "Some";

export function isSomeFn(o: Option): o is Some {
  return o._tag === "Some";
}
