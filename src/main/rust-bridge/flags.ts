// Flags for the Rust sidecar. Everything is off unless CODEBOT_RUST_CORE is set.
//
//   CODEBOT_RUST_CORE=1              start the `codebot-core` sidecar
//   CODEBOT_RUST_GROUPS=app,explorer route these endpoint groups to Rust (needs CODEBOT_RUST_CORE)
//   CODEBOT_RUST_CORE_BIN=/path      use this binary instead of the default lookup

export interface RustBridgeFlags {
  readonly enabled: boolean;
  readonly groups: readonly string[];
  readonly binaryOverride: string | undefined;
}

const TRUE_VALUES = new Set(["1", "true", "on", "yes"]);

export function readRustBridgeFlags(env: Readonly<Record<string, string | undefined>> = process.env): RustBridgeFlags {
  const enabled = TRUE_VALUES.has((env.CODEBOT_RUST_CORE ?? "").trim().toLowerCase());
  const groups = enabled
    ? (env.CODEBOT_RUST_GROUPS ?? "")
        .split(",")
        .map((name) => name.trim())
        .filter((name) => name.length > 0)
    : [];
  const override = env.CODEBOT_RUST_CORE_BIN?.trim();
  return { enabled, groups, binaryOverride: override ? override : undefined };
}
