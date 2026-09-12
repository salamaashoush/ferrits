// tsc-rejects: TS2348
const NativeNew: new (message?: string) => Error = Error;
NativeNew("message");
