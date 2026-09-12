// tsc-rejects: TS2348
class Derived extends Error {}
Derived("message");
