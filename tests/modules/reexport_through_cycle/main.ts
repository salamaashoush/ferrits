// A function re-exported by a file that imported it, inside a three-file
// cycle walked so the importer of the re-export comes before the file that
// re-exports it: the binding is followed to the file that declares it
// rather than copied before that file's functions were collected.
import "./declared.ts";
import { declared } from "./declared.ts";
console.log(declared(2));
