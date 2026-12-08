# Brief p4-workflows
Plan row S7: workflows, routines, webhooks, events, GitHub relay, CRM, projects. Read plan.md S7, agent-runtime-plan.md, status/p2-catalog.md, status/p3-runtime.md. Create crates/workflows and src/main/rust-bridge/workflows.ts.
1. Map the TS code (routines scheduler, cron parsing, webhook routines, workflow nodes in packages/contracts/src/ipc-workflow-nodes.ts, events, projects incl. the new project template/file-map logic) and write docs/rust-migration/workflows-plan.md.
2. Port the pure parts first with conformance fixtures: schedule/cron parsing and next-run computation (timezone-correct, match TS exactly incl. DST), workflow node validation, webhook payload validation/signature checks, project scaffold decisions (which files to copy, never overwrite).
3. No wiring to shared files; list call sites for p4-core.
