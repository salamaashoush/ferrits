import { checkGlobals, readUnknown, runLateFunc, addMaybe } from "./lib.mjs";

console.log("globals:" + checkGlobals({}));
console.log("unknown:" + readUnknown({ label: "pt", x: 10, y: 20 }));
console.log("late:" + runLateFunc());
console.log("add:" + addMaybe(10, 5) + "," + Number.isNaN(addMaybe(10)));
