// A throw nothing catches still runs every `finally` on its way out, before
// it is reported: node unwinds the stack and then prints. This reported from
// the frame that threw, having found no handler, so nothing between was
// unwound. The program's entry and every turn of the loop now hold the one
// catch-all, so the unwinder finds a handler and runs the pads first.
//
// output-diverges: node prints a source excerpt and a stack trace to standard
// error, neither of which this compiler builds. What this pins is standard
// output and the exit status.
function later(): void {
  try {
    throw new Error("from a timer");
  } finally {
    console.log("the timer's finally ran");
  }
}

try {
  console.log("top level");
} finally {
  console.log("top level's finally");
}
setTimeout(later, 1);
setTimeout(() => console.log("never printed"), 50);
export {};
