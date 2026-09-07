// tsc-rejects: TS2322
type Index = 0;
type First = [number, string][Index];
const invalid: First = "wrong";
