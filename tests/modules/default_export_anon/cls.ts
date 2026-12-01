export default class {
  value: number;
  constructor(v: number) {
    this.value = v;
  }
  double(): number {
    return this.value * 2;
  }
}
