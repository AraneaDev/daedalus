import { workspaceCache } from "./workbench-session.js";
import { BUILTIN_SHAPES, FIRST_SHAPE, dialogLabels as labels } from "./workbench-agent-team-model.js";

// The entry point supplies the workbench transport before the board starts polling.
let execute;
function startTeamRequests(send) {
  execute = send;
}

// Sends a team action; resolves with the daemon's reply or throws with the team copy.
async function teamRequest(action, fields) {
  let value;
  try {
    value = await execute(action, fields, { replayUnconfirmed: false });
  } catch (error) {
    if (error.unconfirmed) throw new Error(labels.timed_out);
    if (error.code) throw error;
    throw new Error(labels.not_sent);
  }
  if (!value || !Object.hasOwn(value, "AgentTeam")) throw new Error(labels.unexpected_reply);
  return value.AgentTeam;
}

// What is on its way per workspace, kept apart from the board view so leaving the board and
// coming back never sends a second start: the start or retry, the agent requests it answers,
// a start's outcomes that arrived while the dialog was closed, a stop, and whether a team runs.
const flights = workspaceCache((entry) => entry.start || entry.stop || entry.answering.size);
function flight(workspace) {
  return flights.getOrCreate(workspace, () => ({
    start: null, answering: new Set(), result: null, stop: false, team: null,
  }));
}
// Whether an agent request is being answered, from its row or a dialog.
const answeringRequest = (workspace, request) => flight(workspace).answering.has(request);
// Marks an agent request as being answered until the returned release is called, so neither
// its row nor a dialog answers it again meanwhile.
function holdRequest(workspace, request) {
  const { answering } = flight(workspace);
  answering.add(request);
  return () => answering.delete(request);
}

// Whether an agent request still waits on the board. Needs you shares it.
const requestWaits = (state, request) => Boolean(state?.agent_requests?.some(({ id }) => id === request));

// Shapes are shared across workspaces. Use the built-ins until the first reply.
let shapes = null;
let shapesQueue = Promise.resolve();
const allShapes = () => [...(shapes?.builtin ?? BUILTIN_SHAPES), ...(shapes?.saved ?? [])];
const findShape = (name) => allShapes().find((shape) => shape.name === name);
const isSaved = (name) => Boolean(shapes?.saved.some((shape) => shape.name === name));
const teamShape = (name) => findShape(name) ?? findShape(FIRST_SHAPE) ?? allShapes()[0] ?? { name: FIRST_SHAPE, rows: [] };

function queueShapes(action, fields) {
  const change = shapesQueue.then(async () => {
    const reply = await teamRequest(action, fields);
    if (reply.kind !== "shapes") throw new Error(labels.unexpected_reply);
    shapes = { builtin: reply.builtin, saved: reply.saved };
  });
  // The caller handles this failure. A later read or write must still run.
  shapesQueue = change.catch(() => {});
  return change;
}

export {
  allShapes, answeringRequest, findShape, flight, holdRequest, isSaved, queueShapes, requestWaits,
  startTeamRequests, teamRequest, teamShape,
};
