// `typeof setTimeout` is the type the table declares the global with, and
// `clearTimeout` takes a handle that is not set yet.

let timer: ReturnType<typeof setTimeout> | undefined;
clearTimeout(timer);
timer = setTimeout(() => console.log("never"), 1000);
clearTimeout(timer);
const later: typeof setTimeout = setTimeout;
later(() => console.log("ran"), 1);
