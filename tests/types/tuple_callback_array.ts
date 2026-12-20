// ferrits-refuses: callback over a tuple taking the array itself is not supported
//
// The array a callback is handed as its third parameter is the tuple in node,
// so a write through it is a write to the tuple. Here the method runs on a
// copy of the positions, and that parameter would be the copy.
const t: [number, number] = [1, 2];
t.forEach((x, i, arr) => {
  arr[i] = x + 1;
});
console.log(t);
