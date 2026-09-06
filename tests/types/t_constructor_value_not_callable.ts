// tsc-rejects: TS2348
class Point { x = 1; }
const C = Point;
C();
