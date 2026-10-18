export enum SignatureKind { Call = 0, Construct = 1 }
export function describe(k: SignatureKind): string { return k === SignatureKind.Call ? "call" : "construct"; }
