### Fixed

- The app window uses much less CPU when a chat is open and nothing changes. Before, after a reply
  the chat could keep trying to scroll by less than one pixel, so the window drew again on every
  screen refresh.
