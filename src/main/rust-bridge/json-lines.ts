/**
 * Line framing for the JSON-lines helpers (the Rust hosts and probes).
 *
 * serde_json writes U+2028 and U+2029 raw inside strings (valid JSON), and node:readline ends a line at them as well
 * as at "\n" and "\r". A reply that holds one (a process name, a window title, a stored note, a folder name) would be
 * cut in two halves that do not parse, and the call waiting for it would never settle. Lines here end at "\n" only,
 * found in the bytes ("\n" is never part of a UTF-8 sequence), with a trailing "\r" dropped.
 */
export function onJsonLines(stream: NodeJS.ReadableStream, onLine: (line: string) => void): void {
  let pending: Buffer[] = [];
  stream.on("data", (chunk: Buffer) => {
    let start = 0;
    for (let at = chunk.indexOf(10); at !== -1; at = chunk.indexOf(10, start)) {
      pending.push(chunk.subarray(start, at));
      const line = Buffer.concat(pending).toString("utf8");
      pending = [];
      start = at + 1;
      onLine(line.endsWith("\r") ? line.slice(0, -1) : line);
    }
    if (start < chunk.length) pending.push(chunk.subarray(start));
  });
}

/**
 * `onJsonLines` as source text, for helpers whose reader runs in a worker thread started from source
 * (`new Worker(source, { eval: true })`), where this module cannot be imported.
 */
export const JSON_LINES_WORKER_SOURCE = `function onJsonLines(stream, onLine) {
  let pending = [];
  stream.on("data", (chunk) => {
    let start = 0;
    for (let at = chunk.indexOf(10); at !== -1; at = chunk.indexOf(10, start)) {
      pending.push(chunk.subarray(start, at));
      const line = Buffer.concat(pending).toString("utf8");
      pending = [];
      start = at + 1;
      onLine(line.endsWith("\\r") ? line.slice(0, -1) : line);
    }
    if (start < chunk.length) pending.push(chunk.subarray(start));
  });
}`;
