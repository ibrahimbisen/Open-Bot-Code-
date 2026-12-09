### Changed

- A new agent starts with Claude Opus 5.5 when Claude is connected and you did not set another default model. An agent that creates another agent also uses Opus, unless you name a model. On a joined server, the Opus start also needs the server to be on this version.
- CodeBot asks you to confirm before it changes the model of an agent, also when an agent makes the change or when you switch at a usage limit.
- CodeBot asks you to confirm before it creates an agent that does not use Opus, and before your first message to an agent that does not use Opus. This is also true for channels, the Threads page, message cards and the agent dock.
