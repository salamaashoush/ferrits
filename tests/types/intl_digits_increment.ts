// ferrits-refuses: `roundingIncrement` needs `minimumFractionDigits` and `maximumFractionDigits` written and equal
//
// The digit options are written at the call, so a range the standard refuses
// is known before the program runs. Node answers a `RangeError` when the
// formatter is constructed; here there is nothing to construct.
console.log(new Intl.NumberFormat("en", { maximumFractionDigits: 2, roundingIncrement: 5 }).format(1));
export {};
