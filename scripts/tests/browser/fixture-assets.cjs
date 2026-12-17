const { readdirSync, readFileSync } = require("node:fs");
const { join } = require("node:path");

const assets = join(__dirname, "../../../crates/daedalusd/src/server/web");
const moduleAssets = Object.fromEntries(readdirSync(assets, { withFileTypes: true })
  .filter((entry) => entry.isFile() && entry.name.endsWith(".js"))
  .map(({ name }) => [`/${name}`, [name, "text/javascript"]]));
const iconDirectory = "../../../../../assets/workbench-icons";
const iconAssets = Object.fromEntries(readdirSync(join(assets, iconDirectory), { withFileTypes: true })
  .filter((entry) => entry.isFile() && entry.name.endsWith(".svg"))
  .map(({ name }) => [`/workbench-icons/${name}`, [join(iconDirectory, name), "image/svg+xml"]]));
// Publish live bindings only when the fixture serves the modules.
const moduleProbes = {
  "/workbench.js": [
    "activeWorkspace", "announce", "chooseWorkspace", "daemonEpoch", "eventCursor", "pollTerminal",
    "refreshAll", "refreshEvents", "refreshWorkspace", "resizeOwnedTerminal", "scheduleResize", "screen",
    "setPane", "setWorkspaceRail", "showDialog", "showTerminalRow", "stateFlight", "swapDialog", "terminal", "workspaceId",
  ],
  "/workbench-ui.js": ["byId"],
  "/workbench-settings.js": ["recordSettings", "sharedStates"],
  "/workbench-template-library-ui.js": ["refreshLibrary"],
  "/workbench-workspace-surfaces.js": ["refreshWorkspaceSurface"],
  "/workbench-split-layout.js": ["renderSplitLayout", "splitSelections"],
  "/workbench-agent-board.js": ["boardView", "refreshBoard"],
  "/workbench-agent-plans.js": ["planSelections", "planSelection"],
  "/workbench-agent-team-requests.js": ["flights", "holdRequest"],
  "/workbench-journal.js": ["journalReplays", "recapCursors"],
};
// workbench.js keeps this state in its session store, not in module-level bindings.
const sessionProbes = new Set(["activeWorkspace", "daemonEpoch", "eventCursor", "workspaceId"]);
const probeSource = (path, name) =>
  path === "/workbench.js" && sessionProbes.has(name) ? `session.${name}` : name;

const probeModule = Object.keys(moduleProbes).flatMap((path, index) => [
  `import { fixtureProbe as probe${index} } from "${path}";`,
  `Object.defineProperties(window, Object.getOwnPropertyDescriptors(probe${index}));`,
]).join("\n");

const staticAssets = {
  "/": ["index.html", "text/html"], "/workbench.css": ["workbench.css", "text/css"],
  "/workbench-agent-board.css": ["workbench-agent-board.css", "text/css"],
  "/daedalus.png": ["../../../../../packaging/daedalus.png", "image/png"],
  "/favicon.svg": ["../../../../../packaging/daedalus.svg", "image/svg+xml"],
  ...moduleAssets,
  ...iconAssets,
};

function serveFixtureAsset(path, response, exposeBindings) {
  if (exposeBindings && path === "/fixture-probes.js") {
    response.writeHead(200, { "Content-Type": "text/javascript" });
    response.end(probeModule);
    return true;
  }
  const asset = staticAssets[path];
  if (asset) {
    response.writeHead(200, {
      "Content-Type": asset[1],
      "Content-Security-Policy": "default-src 'self'; connect-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'",
    });
    const source = readFileSync(join(assets, asset[0]));
    if (exposeBindings && path === "/") {
      response.end(source.toString().replace("</head>",
        '<script type="module" src="/fixture-probes.js"></script></head>'));
    } else if (exposeBindings && Object.hasOwn(moduleProbes, path)) {
      const accessors = moduleProbes[path].map((name) =>
        `get ${name}() { return ${probeSource(path, name)}; }`);
      response.end(source.toString() + `\nexport const fixtureProbe = { ${accessors.join(", ")} };\n`);
    } else {
      response.end(source);
    }
    return true;
  }
  return false;
}

module.exports = { assets, serveFixtureAsset };
