declare class Counter {
  static defaultStep: number;
  total: number;
  constructor(initial?: number);
  add(key: string, delta: number): this;
  inc(key: string, delta: number): this;
  hasKey(key: string): boolean;
  getTotal(): number;
}
export { Counter };
export default Counter;
