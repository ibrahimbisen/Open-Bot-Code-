### Added

- Each project folder gets the built-in project template: a `CLAUDE.md` and a `.claude` folder
  with agents, skills and docs. A new agent gets the `.claude` folder in its own folder. OpenBot Code
  copies the template only into a folder that has neither, and never changes or replaces a file
  that exists. The skills come from open-source projects; their licenses are in each skill folder
  and in `NOTICE`. This is on by default. Turn it off in Server settings → Memory → Project files.
  A server must be on the new version.
- Agents keep a short file map of each project in `.claude/docs/file-map.md` to find files faster.
  OpenBot Code never replaces a `file-map.md` that it did not write. This is on by default. Turn it off
  in Server settings → Memory → Project files.
