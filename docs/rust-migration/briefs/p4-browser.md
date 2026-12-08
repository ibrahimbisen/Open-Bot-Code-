# Brief p4-browser
Decision D1 = GO: downloaded Chrome-for-Testing + CDP from Rust + screencast pane (see browser-spike-report.md, status/wp5.md). Plan row S3. Create crates/browser (production; crates/browser-spike stays as the reference) and src/main/rust-bridge/browser.ts.
Chromium and profiles live OUTSIDE the repo in /Users/ibrahimbisen/CodeBot/browser-spike/ (already downloaded; reuse it, do not download again). Never touch the app's real browser profiles or sign-ins. Kill every Chromium you start. Browser runs count as heavy: use heavy-lock.
1. Map src/backend/browser-*.ts and src/main/browser-*.ts into modules; write docs/rust-migration/browser-plan.md with port order.
2. Port the CDP core to production quality: connection/session management, target/tab lifecycle, navigation with waits, the AX snapshot in the existing format (fix the iframe duplicate the spike found, matching TS exactly incl. its duplicate if TS really does that — decide and document), click/type/press/scroll/select, screenshots, screencast with pacing, dialogs, downloads. Conformance tests on local fixture pages vs the TS output.
3. No wiring to shared files; list call sites for p4-core.
