class Counter {
  static made = 0;
  static bump(): number { Counter.made += 1; return Counter.made; }
}
console.log(Counter.bump(), Counter.bump(), Counter.made);
