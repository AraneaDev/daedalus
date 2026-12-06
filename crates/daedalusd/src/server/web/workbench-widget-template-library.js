import { execute, rpc, session } from "./workbench.js";

let templateLibrary = { epoch: null, library: null, read: null };

function currentLibraryConnection() {
  const epoch = session.eventCursor?.epoch;
  if (epoch && templateLibrary.epoch !== epoch) {
    if (templateLibrary.epoch) templateLibrary = { epoch, library: null, read: null };
    else templateLibrary.epoch = epoch;
  }
  return templateLibrary;
}

function libraryConnectionIsCurrent(connection, replyEpoch) {
  return connection === currentLibraryConnection() && (!replyEpoch || !connection.epoch || replyEpoch === connection.epoch);
}

function recordLibrary(connection, library, replyEpoch) {
  if (!libraryConnectionIsCurrent(connection, replyEpoch)) return null;
  if (replyEpoch && !connection.epoch) connection.epoch = replyEpoch;
  if (!connection.library || connection.library.revision <= library.revision) connection.library = library;
  return connection.library;
}

function readLibrary(connection) {
  connection.read ??= execute("widget.template.list", {}, { includeEpoch: true })
    .then(({ value, epoch }) => recordLibrary(connection, rpc(value, "WidgetLibrary"), epoch))
    .finally(() => { connection.read = null; });
  return connection.read;
}

async function updateLibrary(connection, revision, templates, reconnectMessage) {
  if (!libraryConnectionIsCurrent(connection)) throw new Error(reconnectMessage);
  let reply;
  try {
    reply = await execute("widget.template.update", { revision, templates }, { includeEpoch: true });
  } catch (error) {
    if (!libraryConnectionIsCurrent(connection)) throw new Error(reconnectMessage);
    throw error;
  }
  if (!libraryConnectionIsCurrent(connection, reply.epoch)) throw new Error(reconnectMessage);
  const conflict = reply.value.WidgetLibraryConflict;
  const committed = conflict ? null : rpc(reply.value, "WidgetLibrary");
  const library = recordLibrary(connection, conflict ?? committed, reply.epoch);
  return { library, conflict, committed };
}
function syncLibraryConnection() {
  const previous = templateLibrary;
  return currentLibraryConnection() !== previous;
}

export { currentLibraryConnection, libraryConnectionIsCurrent, readLibrary, recordLibrary, syncLibraryConnection, updateLibrary };
