// Strips account data, home paths and the huge initialize payload from recorded traces.
// usage: node sanitize.mjs <inDir> <outDir>
import { readdirSync, readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { realpathSync } from "node:fs";
import { join } from "node:path";
const [inDir, outDir] = process.argv.slice(2);
mkdirSync(outDir, { recursive: true });
const home = homedir();
const tmp = realpathSync(tmpdir());
const fix = (s) => s.split(join(tmp, "wp4-work")).join("$WORK").split(home).join("~");
for (const f of readdirSync(inDir)) {
  const text = readFileSync(join(inDir, f), "utf8");
  if (f.endsWith(".json")) { writeFileSync(join(outDir, f), fix(text)); continue; }
  const out = [];
  for (const line of text.split("\n").filter(Boolean)) {
    const o = JSON.parse(line);
    if (o.d !== "args") {
      const m = JSON.parse(o.l);
      if (m.type === "control_response" && m.response?.response?.commands) {
        const r = m.response.response;
        m.response.response = { _redacted: true, keys: Object.keys(r), claude_code_version: r.claude_code_version };
        o.l = JSON.stringify(m);
      } else if (m.type === "system" && m.subtype === "init") {
        for (const k of ["slash_commands", "skills", "agents", "plugins", "terminal_slash_commands", "capabilities"]) if (k in m) m[k] = [];
        o.l = JSON.stringify(m);
      }
    }
    o.l = fix(o.l);
    out.push(JSON.stringify(o));
  }
  writeFileSync(join(outDir, f), out.join("\n") + "\n");
}
