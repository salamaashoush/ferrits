export class Node {
  #index?: number;
  label = "plain";
  mark(i: number): number {
    this.#index = i;
    return this.#index;
  }
}
