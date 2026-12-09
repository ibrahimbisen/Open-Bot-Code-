### Added

- Remote desktop: the host now decides what viewers may do. In Server Settings > Remote desktop, turn on or off mouse and keyboard, clipboard, file transfer, and lock and restart. The host refuses the clipboard, file transfer and power routes of a viewer that has no permission. With mouse and keyboard off, the viewer app blocks input, but the stream itself does not yet refuse it. Lock and restart are off by default.
- Remote desktop: a viewer can lock the screen and restart the computer (with a confirmation), and send Ctrl+Alt+Del to a Windows computer, when the host allows it. The host writes each action to its remote screen log.
- Remote desktop: a viewer can record the screen to a WebM file with the record button. A red mark shows while it records. On a joined server, the server must also be on this version.
