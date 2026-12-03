### Added

- CodeBot asks before an agent works without Opus: when you change its model, when you create an agent,
  and before the first message to it in a chat, a channel, a thread, a project or the agent dock. Use
  Opus, use the named model anyway, or cancel; a cancelled message stays in the box. CodeBot asks once
  for each agent and model. Without Opus in your list, it asks only for Claude models.
- An agent that wants to give an agent a model other than Opus shows an approval card. A routine, webhook,
  chat app or another agent cannot choose a Claude model below Opus.

### Changed

- A Claude agent below Opus creates new agents with Opus, and an agent whose model is no longer available
  moves to Opus instead of Haiku.
