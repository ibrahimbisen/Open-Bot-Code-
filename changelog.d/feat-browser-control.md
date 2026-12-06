### Added

- Settings > General > Browser has a switch "Agents use the OpenBot Code browser" for this computer. When
  it is off, agents do not get the browser tools, no page opens inside the app, and its open tabs close.
  Agents can still search the web. The switch of a joined server stays in Settings > Advanced features, with
  the server name.
- Settings > General > Browser has "Maximum browser tabs for agents": one limit for all agents together, 3
  by default. When it is reached, the tab that no agent used for the longest time closes first. A tab that
  another agent used in the last 30 seconds while it works stays open, and the agent gets a "tab limit
  reached" message. Tabs that you open, and popups, do not count. A server must be on the new version.
- The left rail has a Browsers page. It shows each open browser tab with its agent, address, last use and
  whether it is visible, and lets you show a tab, close it, or close all agent tabs.

### Changed

- A browser tab of an agent closes when no agent used it or its popups for 1 minute. Before, an idle tab
  only went to sleep after 15 minutes and stayed in the tab list. Tabs that you open, a tab that you look
  at, a sign-in that you do, and a tab where an agent works stay open.
