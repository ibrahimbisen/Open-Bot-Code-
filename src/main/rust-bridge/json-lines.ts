/**
 * Line framing for JSON-lines peers (the Rust hosts and probes, ACP agents).
 *
 * serde_json and JSON.stringify write U+2028 and U+2029 raw inside strings (valid JSON), and node:readline ends a line
 * at them as well as at "\n" and "\r". A reply that holds one (a process name, a window title, a stored note, a folder
 * name) would be cut in two halves that do not parse, and the call waiting for it would never settle. Lines here end at
 * "\n" only, found in the bytes ("\n" is never part of a UTF-8 sequence), with a trailing "\r" dropped; text left
 * without a "\n" when the stream ends is a last line, as with readline. A stream that gives strings (`setEncoding`) is
 * read as their UTF-8 bytes. Gives the function that stops reading.
 */
export function onJsonLines(stream: NodeJS.ReadableStream, onLine: (line: string) => void): () => void {
  let pending: Buffer[] = [];
  const emit = (line: string) => onLine(line.endsWith("\r") ? line.slice(0, -1) : line);
  const data = (input: Buffer | string) => {
    const chunk = typeof input === "string" ? Buffer.from(input, "utf8") : input;
    let start = 0;
    for (let at = chunk.indexOf(10); at !== -1; at = chunk.indexOf(10, start)) {
      pending.push(chunk.subarray(start, at));
      const line = Buffer.concat(pending).toString("utf8");
      pending = [];
      start = at + 1;
      emit(line);
    }
    if (start < chunk.length) pending.push(chunk.subarray(start));
  };
  const end = () => {
    if (pending.length === 0) return;
    const line = Buffer.concat(pending).toString("utf8");
    pending = [];
    emit(line);
  };
  stream.on("data", data);
  stream.on("end", end);
  return () => {
    stream.removeListener("data", data);
    stream.removeListener("end", end);
  };
}

/**
 * `onJsonLines` as source text, for helpers whose reader runs in a worker thread started from source
 * (`new Worker(source, { eval: true })`), where this module cannot be imported.
 */
export const JSON_LINES_WORKER_SOURCE = `function onJsonLines(stream, onLine) {
  let pending = [];
  const emit = (line) => onLine(line.endsWith("\\r") ? line.slice(0, -1) : line);
  const data = (input) => {
    const chunk = typeof input === "string" ? Buffer.from(input, "utf8") : input;
    let start = 0;
    for (let at = chunk.indexOf(10); at !== -1; at = chunk.indexOf(10, start)) {
      pending.push(chunk.subarray(start, at));
      const line = Buffer.concat(pending).toString("utf8");
      pending = [];
      start = at + 1;
      emit(line);
    }
    if (start < chunk.length) pending.push(chunk.subarray(start));
  };
  const end = () => {
    if (pending.length === 0) return;
    const line = Buffer.concat(pending).toString("utf8");
    pending = [];
    emit(line);
  };
  stream.on("data", data);
  stream.on("end", end);
  return () => {
    stream.removeListener("data", data);
    stream.removeListener("end", end);
  };
}`;
