### Changed

- The "Changes & Git" panel now has two clear parts. "Changes" lists the changed files, with a switch between "This chat" and "All uncommitted". "Git tree" shows the commit history as a graph: each branch has its own colored line, merges join the lines, and branch and tag names, the author and the time show on each commit. Click a commit to see its files, and click a file to see its changes. "All" shows the commits of all branches, "Current" only the current branch. Before, both parts showed a list of changed files.
- The Git tree loads 100 commits at a time and draws only the rows on the screen. When the branch list is slow, for example in a cloud folder, it shows the current branch after 4 seconds and tells you why.
