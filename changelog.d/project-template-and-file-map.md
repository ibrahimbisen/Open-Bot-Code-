### Added

- Each project folder gets the built-in project template: a `CLAUDE.md` and a `.claude` folder
  with agents, skills and docs. A new agent gets the `.claude` folder in its own folder. CodeBot
  copies the template only into a folder that has neither, and never changes a file that exists.
  Change it in Server settings → Memory → Project files. A server must be on the new version.
- Agents can keep a short file map of each project in `.claude/docs/file-map.md` to find files
  faster. Turn it on in Server settings → Memory → Project files.
