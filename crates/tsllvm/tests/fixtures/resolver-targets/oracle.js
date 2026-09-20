import { fileURLToPath } from "node:url";
for (const specifier of process.argv.slice(2)) {
  try {
    const path = fileURLToPath(import.meta.resolve(specifier));
    console.log(path.slice(path.lastIndexOf("/") + 1));
  } catch (error) {
    console.log(error.code);
  }
}
