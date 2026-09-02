enum Level { Low = 1, High = 2 }
function name(l: Level): string { return l === Level.Low ? "low" : "high"; }
console.log(name(Level.Low), name(Level.High));
