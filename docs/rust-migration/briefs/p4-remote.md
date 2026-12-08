# Brief p4-remote
Plan row S10: Computer Use + remote desktop clients (cua daemon client, Sunshine/Moonlight launcher, permission windows). Read plan.md S10, status/p2-os.md, docs/architecture/computer-use.md. Create crates/remote and src/main/rust-bridge/remote.ts.
Note: the CURRENT app (read-only at /Users/ibrahimbisen/Library/CloudStorage/CloudSync-CloudSync/Applications/Open Bot Code/CodeBot) has NEW uncommitted remote-desktop features (adaptive quality: src/main/remote-desktop-stream-watch.ts; clipboard both ways: remote-desktop-copy.ts; file transfer: remote-desktop-files.ts; permissions/power: remote-desktop-power.ts, gateway viewerPermits) that are being reviewed now and are not in this branch yet. Port the stable launcher/client parts from this branch; design the Rust side so those features can be added (list them as TODO with their TS file names); do not copy uncommitted files.
1. Sunshine/Moonlight runtime launcher and supervision (sunshine-moonlight-runtime.ts), runtime lock/hash checks.
2. cua-driver daemon client (Computer Use) protocol client.
3. Permission prompts/state as data (UI stays in TS).
Conformance tests against recorded TS behavior; never start real Sunshine on this Mac against the user's live session — use fakes.
