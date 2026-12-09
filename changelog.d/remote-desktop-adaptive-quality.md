### Added

- Remote desktop has a quality menu: Auto, High, Balanced and Low. OpenBot Code keeps your choice for
  each server. The server must also be on the new version.

### Changed

- Remote desktop now streams at the shared screen's own resolution, up to 4K, in place of a fixed
  1920×1080.
- In Auto quality, remote desktop finds a slow or frozen stream in about 3 seconds, not 20 seconds.
  It lowers the bitrate, then the frame rate, then the resolution, and raises them again when the
  connection stays good.
