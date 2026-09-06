// tsc-rejects: TS2348
interface Factory { new(): object; }
function incorrect(factory: Factory): object { return factory(); }
