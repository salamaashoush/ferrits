const iterator: symbol = Symbol.iterator;
console.log(iterator === Symbol.iterator, iterator === Symbol.for("Symbol.iterator"));
console.log(iterator.description, Symbol.keyFor(iterator));
console.log(globalThis.Symbol.iterator === iterator);
const symbols: symbol[] = [
  Symbol.asyncIterator, Symbol.hasInstance, Symbol.isConcatSpreadable,
  Symbol.iterator, Symbol.match, Symbol.matchAll, Symbol.replace, Symbol.search,
  Symbol.species, Symbol.split, Symbol.toPrimitive, Symbol.toStringTag,
  Symbol.unscopables, Symbol.dispose, Symbol.asyncDispose
];
for (const value of symbols) {
  console.log(value.toString(), Symbol.keyFor(value), value === Symbol.for(value.description ?? ""));
}
