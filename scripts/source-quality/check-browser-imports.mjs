import { readFileSync } from "node:fs";
import { dirname, relative, resolve } from "node:path";
import { parse } from "espree";

const modules = new Map(process.argv.slice(2).map((path) => {
  const file = resolve(path);
  const { body } = parse(readFileSync(file, "utf8"), { ecmaVersion: "latest", sourceType: "module" });
  const imports = body.flatMap(({ source }) => source ? [resolve(dirname(file), source.value)] : []);
  return [file, imports];
}));

const visiting = new Set();
const visited = new Set();
const display = (file) => relative(process.cwd(), file);

function visit(file) {
  if (visited.has(file)) return;
  if (visiting.has(file)) {
    const stack = [...visiting];
    const cycle = [...stack.slice(stack.indexOf(file)), file];
    throw new Error("Browser module import cycle:\n  " + cycle.map(display).join("\n  → "));
  }
  visiting.add(file);
  for (const imported of modules.get(file)) {
    if (!modules.has(imported)) {
      throw new Error(display(file) + " imports an unchecked browser module " + display(imported));
    }
    visit(imported);
  }
  visiting.delete(file);
  visited.add(file);
}

try {
  for (const file of modules.keys()) visit(file);
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
