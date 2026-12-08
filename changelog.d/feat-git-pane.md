### Fixed

- The Git pane finds the repository of a project when it is in a subfolder of the project folder (one or two levels down). Before, the pane said "This folder is not a git repository." When a project has more than one repository, choose one in the pane. The pane keeps your choice for the project.
- The Git pane works in cloud folders, such as CloudStorage and iCloud Drive folders with files that are only in the cloud. Git no longer waits to download all files to show the changes. When Git takes too long, the pane tells you that the folder is a slow cloud folder and shows a Retry button. Before, it showed no changes or "This folder is not a git repository."
