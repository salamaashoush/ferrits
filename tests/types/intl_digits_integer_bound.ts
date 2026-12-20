// ferrits-refuses: `minimumIntegerDigits` is 0, and the standard takes 1 to 21
//
// The digit options are written at the call, so a range the standard refuses
// is known before the program runs. Node answers a `RangeError` when the
// formatter is constructed; here there is nothing to construct.
console.log(new Intl.NumberFormat("en", { minimumIntegerDigits: 0 }).format(1));
export {};
