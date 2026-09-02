// tsllvm-refuses: a rest parameter is an array
function f(...args: [number, string]): string { return `${args[0]}${args[1]}`; }
console.log(f(1, "s"));
