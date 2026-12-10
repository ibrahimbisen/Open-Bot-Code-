### Fixed

- In a long agent chat with teammate messages, an older message no longer shows near the end of the chat after
  you send a message. You do not have to open the agent again to see the correct order. On a joined server, the
  server must also be on this version.
- When an agent got a teammate's result and ended its turn with no answer, OpenBot Code now tells the agent in
  the second run that its last turn had no answer, so the agent gives you the result. Before, the second run sent
  the same result again with no note, the agent often ended empty again, and the chat showed "received the
  results from its teammates, then ended the turn with no answer".
- Keep a Claude agent's background subagents running when the agent answers a teammate update or a routine run
  with nothing to report. Before, OpenBot Code could stop that quiet turn, and Claude Code then also stopped the
  running subagents, so the agent never finished the work it waited for. On a joined server, the server must also
  be on this version.
