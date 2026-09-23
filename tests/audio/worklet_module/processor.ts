// A worklet module's top level, run once per global scope however many times
// it is added.
let evaluated = 0;
evaluated++;
if (evaluated !== 1) throw new Error("evaluated twice");
