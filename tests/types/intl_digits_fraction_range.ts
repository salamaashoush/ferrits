// ferrits-refuses: `minimumFractionDigits` is 5 and `maximumFractionDigits` is 2
//
// The digit options are written at the call, so a range the standard refuses
// is known before the program runs. Node answers a `RangeError` when the
// formatter is constructed; here there is nothing to construct.
console.log(new Intl.NumberFormat("en", { minimumFractionDigits: 5, maximumFractionDigits: 2 }).format(1));
export {};
