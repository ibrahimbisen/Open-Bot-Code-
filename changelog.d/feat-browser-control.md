### Added

- Settings > General > Browser has a switch "Agents use the OpenBot Code browser". When it is off, agents do
  not get the browser tools, no page opens inside the app, and its open tabs close. Agents can still search
  the web. It is the same switch as Settings > Advanced features > Browser.
- Settings > General > Browser has "Maximum browser tabs for agents": one limit for all agents together, 3
  by default. When it is reached, the tab that no agent used for the longest time closes first. When each
  tab is in use, the agent gets a "tab limit reached" message. A server must be on the new version.
- The left rail has a Browsers page. It shows each open browser tab with its agent, address, last use and
  whether it is visible, and lets you show a tab, close it, or close all.

### Changed

- A browser tab of an agent closes when no agent used it for 1 minute. Before, an idle tab only went to
  sleep after 15 minutes and stayed in the tab list. A tab that you look at, a sign-in that you do, and a
  tab where an agent works stay open.
