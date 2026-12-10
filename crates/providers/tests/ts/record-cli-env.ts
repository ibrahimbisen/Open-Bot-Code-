// Records configuredCliPath (src/backend/cli.ts) and the home folder readers (codexHomeDirectory, kimiHomeDirectory,
// kimiCodeHomeDirectory of src/backend/process-confinement.ts) into tests/fixtures/cli-env.cases.json, for
// cli_env.rs. Run: bun crates/providers/tests/ts/record-cli-env.ts
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { AGENT_PROVIDERS } from "../../../../packages/contracts/src/agent-providers";
import { configuredCliPath } from "../../../../src/backend/cli";
import { codexHomeDirectory, kimiCodeHomeDirectory, kimiHomeDirectory } from "../../../../src/backend/process-confinement";

const values: Array<string | null> = [
  null,
  "",
  "   ",
  "/opt/codex/bin/codex",
  "  /opt/codex/bin/codex \n",
  "\t/x/y\r\n",
  "\u00a0/x/nbsp\u2028",
  "\ufeff/x/bom\u3000",
  "\u0085/x/nel\u0085",
  "\u200b/x/zwsp",
  "C:\\Program Files\\Codex\\codex.exe ",
  "/x/with space/codex",
];
const homes = ["/home/u", "/home/u/", "C:\\Users\\u"];

const paths: Array<{ provider: string; variable: string; value: string | null; result: string | null }> = [];
for (const provider of AGENT_PROVIDERS) {
  const variable = `CODEBOT_${provider.toUpperCase()}_PATH`;
  for (const value of provider === "codex" ? values : [null, " /p/" + provider + " "]) {
    const saved = process.env[variable];
    if (value === null) delete process.env[variable];
    else process.env[variable] = value;
    paths.push({ provider, variable, value, result: configuredCliPath(provider) });
    if (saved === undefined) delete process.env[variable];
    else process.env[variable] = saved;
  }
}

const readers = { codex: ["CODEX_HOME", codexHomeDirectory], kimi: ["KIMI_SHARE_DIR", kimiHomeDirectory], kimiCode: ["KIMI_CODE_HOME", kimiCodeHomeDirectory] } as const;
const homesOut: Array<{ reader: string; value: string | null; home: string; result: string }> = [];
for (const [reader, [variable, read]] of Object.entries(readers)) {
  for (const value of values) {
    for (const home of homes) {
      const env: NodeJS.ProcessEnv = value === null ? {} : { [variable]: value };
      homesOut.push({ reader, value, home, result: read(env, home) });
    }
  }
}

const out = join(import.meta.dirname, "..", "fixtures", "cli-env.cases.json");
writeFileSync(out, `${JSON.stringify({ platform: process.platform, paths, homes: homesOut }, null, 1)}\n`);
console.log(`cli-env: ${paths.length} paths, ${homesOut.length} homes`);
process.exit(0);
