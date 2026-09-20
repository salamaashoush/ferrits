// tsc-rejects: TS2322
const args: Parameters<typeof Math.pow> = [1, 2, 3];
console.log(args.length);
