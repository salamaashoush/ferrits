// ferrits-refuses: `rmSync` reads its options off an object whose members its type names, and this is a `Record<string, boolean>`
//
// A record's keys are known as the program runs, and an option is read off
// the type of the value holding it: which members there are, and whether
// each is a constant, a load or possibly missing. A record says none of
// that, so the options are refused rather than read as none.
import * as fs from "node:fs";

const options: Record<string, boolean> = {};
options["force"] = true;
fs.rmSync("./options-in-a-record", options);
