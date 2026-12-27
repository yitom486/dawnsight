import { isDeepStrictEqual } from "node:util";

const single = ["ref", "afterAnchor", "quote"];
const series = ["ref", "season", "episode", "afterAnchor", "quote"];
const coordinate = n => Number.isInteger(n) && n >= 0 && n <= 0xffffffff;
const nonempty = text => typeof text === "string" && text.trim().length > 0;

// Decode only the current host format. Keep the original handles and row order
// for the synthetic agent's citation and MCP checks.
export function decodeWatchedPrompt(input, profile) {
  if (profile !== "watched" && profile !== "watched-visual") return null;
  const header = profile === "watched" ? "Dawnsight watched-dialogue.v4" : "Dawnsight watched-visual.v2";
  const lines = input.trim().split(/\r?\n/);
  if (lines[0] !== header) throw Error("Unexpected watched prompt version");
  const data = JSON.parse(lines.at(-1));
  if (!data || !nonempty(data.question) || !Array.isArray(data.cues) || data.cues.length > 96) {
    throw Error("Invalid watched prompt payload");
  }
  const cross = Object.hasOwn(data, "current");
  const { question, current, columns } = data;
  if (cross && (!Array.isArray(current) || current.length !== 2 || !current.every(coordinate))) {
    throw Error("Invalid current episode");
  }
  if (Object.keys(data).length !== (cross ? 4 : 3) || !isDeepStrictEqual(columns, cross ? series : single)) {
    throw Error("Invalid watched prompt columns or extra fields");
  }
  const refs = new Set();
  const cues = data.cues.map(row => {
    if (!Array.isArray(row) || row.length !== columns.length) throw Error("Invalid watched row length");
    const cue = Object.fromEntries(columns.map((key, i) => [key, row[i]]));
    if (typeof cue.afterAnchor !== "boolean" || !nonempty(cue.quote) ||
        (cross && (!coordinate(cue.season) || !coordinate(cue.episode)))) {
      throw Error("Invalid watched row values");
    }
    if (typeof cue.ref !== "string" || !/^\d+-\d+:\d+$/.test(cue.ref) || refs.has(cue.ref)) {
      throw Error("Expected a complete, unique initial reference");
    }
    refs.add(cue.ref);
    return cue;
  });
  return cross ? { question, current, cues } : { question, cues };
}
