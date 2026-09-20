class Counter {
  value = 7n;
  ticks = 0;
  add(value: bigint): void {
    this.value = BigInt.asUintN(64, this.value + value);
    this.ticks++;
  }
}

function local(count: number): bigint {
  const counter = new Counter();
  const alias = counter;
  for (let i = 0; i < count; i++) {
    counter.add(BigInt(i));
    alias.add(3n);
  }
  console.log(counter.ticks, alias.value === counter.value);
  return counter.value;
}

function choose(first: boolean): bigint {
  const a = new Counter();
  const b = new Counter();
  const alias = first ? a : b;
  alias.add(1n << 100n);
  a.add(11n);
  b.add(13n);
  return a.value * 100n + b.value;
}

function replacement(): bigint {
  let current = new Counter();
  const first = current;
  for (let i = 0; i < 4; i++) {
    current = new Counter();
    current.add(BigInt(i));
  }
  return first.value * 100n + current.value;
}

function returned(value: bigint): Counter {
  const counter = new Counter();
  counter.add(value);
  return counter;
}

function throws(): bigint {
  const counter = new Counter();
  try {
    for (let i = 0n; i < 4n; i += 1n) counter.add(12n / (2n - i));
  } catch (error) { console.log(error instanceof RangeError); }
  return counter.value;
}

function captured(): bigint {
  const counter = new Counter();
  function change(): void { counter.add(99n); }
  change();
  return counter.value;
}

console.log(local(0), local(100), choose(false), choose(true));
console.log(replacement(), returned(-10n).value, throws(), captured());
