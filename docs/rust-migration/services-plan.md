# S5 services plan (id p5-services, crate `crates/services`, lib `codebot_services`)

Adapter: `src/main/rust-bridge/services.ts`, flag `CODEBOT_RUST_SERVICES` (off by default). Methods are named `services:*`.
Already ported elsewhere (not repeated here): `crates/workspace` (explorer, git, watch, file map, dev "local servers") and
`crates/catalog` (SKILL.md frontmatter, skill zip inspection, home/workspace skill folder scans, plugin catalog,
agent template snapshot checks, memory read side, `op` and Proton `pass-cli` runners, vault website rules).

Finding: the TS app has NO `pass` (unix password-store) driver and Bitwarden has no `bw` runner in `password-managers/`;
`bw` lives in `src/main/bitwarden-connector-service.ts` (connector). So brief item 3 means: Bitwarden `bw` (new), `op` and
`pass-cli` (done in catalog; only checked for gaps), and no `pass`.
"Local model servers" in p2-workspace are dev-server processes; the model servers (Ollama, LM Studio, vLLM monitor) in
`src/main/local-model-servers/` are NOT ported: that is item 4.

| Order | TS source (lines) | Rust module | Notes |
|---|---|---|---|
| 1 | `skill-learning-preference-store.ts` (62), `managed-skill-service.ts` (287), `local-skill-library.ts` listing/revision rules (356), `skill-folder-discovery.ts` (done in catalog) | `skill_state.rs` | file-based install state: preference file, ownership marker, managed skill sync, chat listing, local library revisions. No network (`skill-marketplace-service`, `github-skill-source`, `agent-marketplace-service` stay TS). |
| 2 | `custom-agent-store.ts` (234), `custom-agent-changes.ts` (142), `ipc/custom-agent-inputs.ts` (91), `acp-agent-command.ts` (91), contracts `ipc-custom-agents.ts` | `custom_agents.rs` | validation, command form, store load/save/remove with a `Cipher` trait, save-if-unchanged merge rules. ACP check/resolve process parts stay TS. |
| 3 | `bitwarden-connector-service.ts` (619), `password-managers/*` (done in catalog: op, pass-cli) | `bitwarden.rs` | `bw` argument building, `bw status`/folder/item output parsing, error states, fake-CLI tests. Never calls a real CLI. |
| 4 | `local-model-servers/prometheus-text.ts` (82), `gpu-status.ts` (165), `server-measure.ts` (406, parsers), `server-read.ts` (124, failure mapping), `monitor.ts` (519, host scan targets), `ipc/local-model-servers-inputs.ts` (87) | `model_servers.rs` | parsing and status mapping; HTTP reads stay a trait (mock in tests). |
| 5 | `github-connector-config.ts` (14), `*-connector-store.ts` (94+112+116) | `connectors.rs` | config parsing, encrypted envelope record stores (Cipher trait), size and shape validation. OAuth/network flows stay TS. |

Conformance: `tests/conformance/fixtures/svc-*.json` (format of `tests/conformance/fixture.ts`), recorded from the TS code by
`src/main/rust-bridge/services.test.ts` (set `SERVICES_WRITE_FIXTURES=1`), replayed by `crates/services/tests/conformance.rs`
through `codebot_services::dispatch::call`. File scenarios carry a `files` map; the recorded outcome includes the resulting tree.

## Addendum: skills install tracking and local skills from a folder
- `skill-marketplace-service.ts` (lock file reading, `installedState`, `listInstalled`, descriptions) maps to `crates/services/src/skill_install.rs`. Lock writing and the network are not ported.
- `local-skill-library.ts` `create` / `revise` from a folder, and `skill-package.ts` `archiveDirectory`, map to `skill_source.rs` and `LocalSkillLibrary::create_from_source` / `revise_from_source`.
- Conformance: scenario method `services:skills.installState`; `services:skills.localLibrary` ops `createSource` / `reviseSource` with `zipContents` comparison (zip writers differ in bytes).
