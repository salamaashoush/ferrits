// tsc-rejects: TS2322
const pair: [string, number] = ["before", 1];
pair[0] = 2;
