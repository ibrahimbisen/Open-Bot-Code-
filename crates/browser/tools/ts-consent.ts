// Reference run of the REAL TS refuseCookieBanners / stopCookieBanners: records the scripts they send and
// the label matcher result for a case list (the label regexp is read from the sent script).
// Usage (repo root): bun run --tsconfig-override crates/browser/tools/tsconfig.json crates/browser/tools/ts-consent.ts crates/browser/tests/golden/consent.ts.json
import { writeFileSync } from "node:fs";
import { CONSENT_WORLD, refuseCookieBanners, stopCookieBanners } from "../../../src/backend/browser-consent";

const sent: { world: number; code: string }[] = [];
const contents = (url: string) =>
  ({
    getURL: () => url,
    isDestroyed: () => false,
    executeJavaScriptInIsolatedWorld: (world: number, scripts: { code: string }[]) => {
      for (const script of scripts) sent.push({ world, code: script.code });
      return Promise.resolve(undefined);
    },
  }) as never;

refuseCookieBanners(contents("https://example.com/"));
refuseCookieBanners(contents("http://example.com/"));
refuseCookieBanners(contents("file:///tmp/x.html"));
refuseCookieBanners(contents("about:blank"));
stopCookieBanners(contents("https://example.com/"));

// The label regexp as the page script builds it.
const source = /new RegExp\(("(?:[^"\\]|\\.)*"), "u"\)/u.exec(sent[0]?.code ?? "");
const label = new RegExp(JSON.parse(source?.[1] ?? '""') as string, "u");
const normalise = (text: string) => text.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, " ").trim();
const labels = [
  "Reject all", "Reject All Cookies", "Decline", "decline optional cookies", "Deny", "Refuse all", "disagree",
  "I do not accept", "Do not agree", "Necessary cookies only", "Use only necessary cookies", "Only essential",
  "Allow only required cookies", "Continue without accepting", "Continue without consent", "Alle ablehnen",
  "Cookies ablehnen", "Nur notwendige Cookies akzeptieren", "Nur essenzielle", "Tout refuser", "Refuser",
  "Continuer sans accepter", "Rechazar todas las cookies", "Rechazar todo", "Rifiuta tutti", "Odrzuć wszystkie",
  "Alles weigeren", "Weigeren", "Rejeitar todos", "Accept all", "Accept", "I agree", "Manage preferences",
  "Reject", "Reject cookies please", "", "Rejected", "Odrzuć", "Rechazar las cookies", "Nur notwendige",
  "Allow necessary only", "Accept only necessary cookies", "Use strictly necessary cookies only",
  "REJECT ALL!", "Reject-all", "Refuse   all", "Tout  Refuser!", "Ablehnen", "Nein, ablehnen", "Rifiuta",
];
const matches = labels.map((text) => ({ text, normalised: normalise(text), match: label.test(normalise(text)) }));
writeFileSync(outFile(), JSON.stringify({ world: CONSENT_WORLD, sent, matches }, null, 1));
function outFile(): string {
  return process.argv[2] as string;
}
console.log(sent.length, matches.filter((m) => m.match).length);
