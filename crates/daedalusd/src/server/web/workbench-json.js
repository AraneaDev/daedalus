const workbenchJsonStrings = /"(?:[^"\\]|\\[\s\S])*"/g;
const workbenchJsonTokens = /"(?:[^"\\]|\\[\s\S])*"|-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?/g;

// Preserve integer tokens that Number cannot represent. Temporary marker strings
// are checked against the document so literal user strings keep their own type.
export function parseWorkbenchJson(source) {
  const parsed = JSON.parse(source);
  if (!/\d{16}/.test(source)) return parsed;
  for (;;) {
    const marker = "\0" + crypto.randomUUID() + ":";
    let converted = false;
    let collision = false;
    const json = source.replace(workbenchJsonTokens, (token) => {
      if (token[0] === '"') {
        if (token.includes("\\") && JSON.parse(token).startsWith(marker)) collision = true;
      } else if (/^-?\d+$/.test(token) && !Number.isSafeInteger(Number(token))) {
        converted = true;
        return JSON.stringify(marker + token);
      }
      return token;
    });
    if (!converted) return parsed;
    if (!collision) return JSON.parse(json, (_, value) =>
      typeof value === "string" && value.startsWith(marker) ? BigInt(value.slice(marker.length)) : value);
  }
}

export function stringifyWorkbenchJson(value, space) {
  for (;;) {
    const marker = "\0" + crypto.randomUUID() + ":";
    let converted = false;
    let collision = false;
    const json = JSON.stringify(value, (key, item) => {
      if (key.startsWith(marker) || (typeof item === "string" && item.startsWith(marker))) collision = true;
      if (typeof item !== "bigint") return item;
      converted = true;
      return marker + item;
    }, space);
    if (!converted) return json;
    if (!collision) {
      const prefix = JSON.stringify(marker).slice(0, -1);
      return json.replace(workbenchJsonStrings, (token) => token.startsWith(prefix) ? token.slice(prefix.length, -1) : token);
    }
  }
}
