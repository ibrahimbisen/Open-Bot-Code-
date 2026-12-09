# Structure

The folder tree, with one line per folder.

**Update rule:** change this file in the same turn that you add or remove a file or a
folder. See `CLAUDE.md` section 4.

```
.
├── CLAUDE.md          The rules for the agent
└── .claude/
    ├── docs/          Overview, decisions, structure
    ├── lessons/       LESSONS.md — what past sessions learned
    ├── skills/        Skills this project loads
    ├── agents/        Subagents this project can start
    ├── commands/      Slash commands
    └── output-styles/ Reply styles
```

| Folder | What goes in it | What does not |
|---|---|---|
| `.claude/docs/` | Facts about this project | Notes for one session |
| `.claude/lessons/` | Lessons that name a file, a number, or a command | Vague advice |

## The agents

12 agents. Each runs in its own context window and returns a short report.

| Agent | Model | What it does |
|---|---|---|
| `assumption-critic` | haiku | Checks what a plan takes for granted, before you build it |
| `codebase-scout` | haiku | Maps where the relevant code lives, so you do not read 30 files |
| `copy-critic` | sonnet | Marks every weak line of marketing copy, and rewrites it |
| `dependency-check` | sonnet | Says which package upgrade is safe and which one breaks you |
| `doc-updater` | haiku | Writes the change into the 3 doc files, in the same turn |
| `lesson-scout` | haiku | Brings the past lessons that apply, before the task starts |
| `log-triage` | haiku | Turns a 5000 line log into the 3 real errors |
| `skill-librarian` | sonnet | Keeps the .claude folder correct, and finds duplicates |
| `ste-checker` | sonnet | Lists every sentence in a document that breaks an STE rule |
| `ui-reviewer` | sonnet | Opens a page in a browser and reports what is wrong with it |
| `verifier` | sonnet | Runs the tests and the build, and reports only what failed |
| `web-researcher` | sonnet | Answers one question from the open web, with its sources |

`lesson-scout`, `codebase-scout` and `assumption-critic` run before the work. `doc-updater` and `verifier` run after it. See `CLAUDE.md`.
