### Changed

- Agents use fewer tokens. An agent continues a plan automatically at most 5 times, not 8. CodeBot
  compacts a chat when 65% of its context is full, not 80%.
- Claude subagents run on Opus with medium effort when you, an instruction file or the subagent
  definition do not choose a model or effort. A `CLAUDE_CODE_SUBAGENT_MODEL` or
  `CLAUDE_CODE_SUBAGENT_EFFORT` variable that you set stays. With a custom Claude address, CodeBot
  does not choose the subagent model.
