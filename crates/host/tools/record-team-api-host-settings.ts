// biome-ignore-all lint: fixture recorder, run by hand with bun.
// Records the host settings routes of the TypeScript Team API server (`route-host-timezone.ts`,
// `route-host-personality.ts`, `route-host-turn-limits.ts`, `route-host-signal-home.ts`; setup:
// `team-api-recorder.ts`) with the stores of `application-services.ts` in a fresh data folder: no account (no Signal
// servers listed), no WebRTC home, no host memory turn limit, the system time zone. Writes
// `tests/fixtures/team-api-host-settings.json`; the core test `crates/core/tests/team_api_host_settings.rs` replays it
// against the Rust server with the Rust host admin services. Owner SRV3. Run:
//   . $OBC/tools/env.sh; export OBC; $OBC/tools/heavy.sh ~/.bun/bin/bun crates/host/tools/record-team-api-host-settings.ts
// `admin.voiceModel` is not recorded: the app passes it only in server mode or in a local server child.

const { record, owner, member, post, SIGN_IN, userData, Effect } = await import("./team-api-recorder");
const { join } = await import("node:path");
const { ServerTimezonePreferenceStore, SERVER_TIMEZONE_PREFERENCE_FILE } = await import(
  "../../../src/main/server-timezone-preference-store"
);
const { ServerPersonalityPreferenceStore } = await import("../../../src/main/server-personality-preference-store");
const { HostTurnLimitsPreferenceStore } = await import("../../../src/main/host-turn-limits-preference-store");
const { HostSignalHomeService, SIGNAL_HOME_PREFERENCE_FILE } = await import("../../../src/main/host-signal-home");

const systemTimezone = () => Intl.DateTimeFormat().resolvedOptions().timeZone;
const admin = {
  timezone: new ServerTimezonePreferenceStore(join(userData, SERVER_TIMEZONE_PREFERENCE_FILE), systemTimezone),
  personality: new ServerPersonalityPreferenceStore(join(userData, "codebot-server-personality-v1.json")),
  turnLimits: new HostTurnLimitsPreferenceStore(join(userData, "codebot-host-turn-limits-v1.json"), () => null),
  signalHome: new HostSignalHomeService({
    path: join(userData, SIGNAL_HOME_PREFERENCE_FILE),
    fetch: () => Promise.reject(new Error("No network in this recording.")),
    listHomes: () => Effect.succeed([]),
    currentHome: () => null,
    followHome: () => Effect.void,
  }),
};

const ALL = "host-timezone-v1,host-personality-v1,host-turn-limits-v1,host-signal-home-v1";
const OWNER = owner(ALL);
const MEMBER = member(ALL);
const ask = (name: string, target: string, body: unknown, headers: Record<string, string> = OWNER) =>
  post(name, target, body, headers);
const H = "/v1/admin/host";
const entries = [
  ...SIGN_IN,
  // Time zone (admin for both routes).
  ask("time zone without the capability", `${H}/timezone`, {}, owner()),
  ask("time zone as a member", `${H}/timezone`, {}, MEMBER),
  ask("time zone", `${H}/timezone`, {}),
  ask("set a time zone", `${H}/timezone/update`, { timezone: "Europe/Paris" }),
  ask("set an unknown time zone", `${H}/timezone/update`, { timezone: "Mars/Olympus" }),
  ask("set a time zone without the field", `${H}/timezone/update`, {}),
  ask("set the time zone back to the system", `${H}/timezone/update`, { timezone: null }),
  ask("time zone after the changes", `${H}/timezone`, {}),
  // Personality (members read it; the body is read before the role check of the update).
  ask("personality without the capability", "/v1/host/personality", {}, owner()),
  ask("personality as a member", "/v1/host/personality", {}, MEMBER),
  ask("personality update as a member", `${H}/personality/update`, { responseStyle: "classic" }, MEMBER),
  ask("personality update with bad JSON as a member", `${H}/personality/update`, "{nope", MEMBER),
  ask("set a response style", `${H}/personality/update`, { responseStyle: "classic" }),
  ask("set an unknown response style", `${H}/personality/update`, { responseStyle: "loud" }),
  ask("set an empty personality", `${H}/personality/update`, {}),
  ask("personality after the changes", "/v1/host/personality", {}),
  // Turn limits (admin for both routes).
  ask("turn limits as a member", `${H}/turn-limits`, {}, MEMBER),
  ask("turn limits", `${H}/turn-limits`, {}),
  ask("set the turn limits", `${H}/turn-limits/update`, { turnLimit: 40, agentTaskLimit: 8 }),
  ask("set a bad turn limit", `${H}/turn-limits/update`, { turnLimit: -1, agentTaskLimit: null }),
  ask("set turn limits without fields", `${H}/turn-limits/update`, {}),
  ask("turn limits after the changes", `${H}/turn-limits`, {}),
  // Signal home (members read it).
  ask("Signal home as a member", `${H}/signal-home`, {}, MEMBER),
  ask("Signal home update as a member", `${H}/signal-home/update`, { home: null }, MEMBER),
  ask("set an unknown Signal home", `${H}/signal-home/update`, { home: "nowhere" }),
  ask("set a bad Signal home", `${H}/signal-home/update`, { home: 5 }),
  ask("set the automatic Signal home", `${H}/signal-home/update`, { home: null }),
  ask("Signal home", `${H}/signal-home`, {}),
  // The voice model is not passed: unsupported.
  ask("voice model", `${H}/voice-model`, {}, owner(`${ALL},host-voice-model-v1`)),
  { name: "GET of the time zone route", method: "GET", target: `${H}/timezone`, headers: OWNER },
];

await record("team-api-host-settings.json", { admin }, entries);
