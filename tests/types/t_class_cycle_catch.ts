// tsc-rejects: TS2506
try {
  class Circular extends Circular {}
  console.log(Circular);
} catch (error) {
  console.log(error);
}
