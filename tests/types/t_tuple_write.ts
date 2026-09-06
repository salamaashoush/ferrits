const pair: [string, number] = ["before", 1];
pair[0] = "after";
pair[1] += 2;
console.log(pair[0], pair[1]++);
console.log(pair[1]);
const other: [string, number] = ["other", 5];
pair[0] = other[0];
console.log(pair[0], other[0]);
