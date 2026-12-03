### Added

- CodeBot asks before an agent works on a Claude model below Opus: when you change its model, when you
  create an agent, and before the first message to it in a chat, a channel, a thread, a project or the
  agent dock. Use Opus, keep the named model, or cancel; a cancelled message stays in the box. CodeBot
  asks once for each agent and model. It does not ask for models of other companies.
- An agent that wants to give an agent a Claude model below Opus shows an approval card. A routine, webhook,
  chat app or another agent cannot choose such a model, but can give out work that keeps
  the model of the agent.

### Changed

- A Claude agent below Opus creates new agents with Opus, and an agent whose model is no longer available
  moves to Opus instead of Haiku.
- The automatic backup model never uses Haiku. It skips Haiku in your saved order. With no other backup, the
  work waits for the usage limit, and the chat says why.

### Fixed

- A held Enter key does not press the button of a dialog that just opened.
