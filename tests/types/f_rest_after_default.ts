function tagged(label = "-", ...args: ReadonlyArray<number>): string {
  return `${label}:${args.join(",")}`;
}

console.log(tagged(), tagged("a", 1));
