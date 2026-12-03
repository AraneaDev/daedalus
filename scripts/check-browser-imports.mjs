import { readdirSync, readFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { SourceTextModule } from "node:vm";

const directory = fileURLToPath(new URL("../crates/daedalusd/src/server/web/", import.meta.url));
const modules = new Map(readdirSync(directory)
  .filter((name) => name.endsWith(".js"))
  .map((name) => {
    const path = join(directory, name);
    return [path, new SourceTextModule(readFileSync(path, "utf8"), { identifier: path })];
  }));
const entry = join(directory, "workbench-entry.js");
if (!modules.has(entry)) throw new Error("Missing browser workbench entry point");

const visiting = new Set();
const visited = new Set();
const display = (path) => relative(directory, path);

function importedModule(specifier, importer) {
  const path = resolve(dirname(importer.identifier), specifier);
  if (!specifier.startsWith("./") || !modules.has(path)) {
    throw new Error(display(importer.identifier) + " imports an unknown browser module " + specifier);
  }
  return modules.get(path);
}

function visit(module) {
  if (visited.has(module)) return;
  if (visiting.has(module)) {
    const stack = [...visiting];
    const cycle = [...stack.slice(stack.indexOf(module)), module];
    throw new Error("Browser module import cycle: " + cycle.map(({ identifier }) => display(identifier)).join(" -> "));
  }
  visiting.add(module);
  for (const specifier of module.dependencySpecifiers) visit(importedModule(specifier, module));
  visiting.delete(module);
  visited.add(module);
}

for (const module of modules.values()) visit(module);
for (const module of modules.values()) {
  if (module.status === "unlinked") await module.link(importedModule);
}
