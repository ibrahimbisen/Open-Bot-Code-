### Changed

- An idle Claude agent now frees its memory 1 minute after its turn ends. Before, its Claude process stayed open for 5 minutes. The next message opens the same session again, so the agent keeps its chat; its reply can start a little later. An agent that can still answer on its own, for example after background work or a late message, keeps the 5 minutes. On a joined server, the server must also be on this version.
