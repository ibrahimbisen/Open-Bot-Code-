ObjC.import("CoreGraphics");
ObjC.import("Foundation");
const pid = Number($.NSProcessInfo.processInfo.environment.objectForKey("CODEBOT_E2E_PID").js);
const rows = ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo($.kCGWindowListOptionAll, 0))) || [];
JSON.stringify(
  rows
    .filter((row) => row.kCGWindowOwnerPID === pid)
    .map((row) => ({
      onscreen: row.kCGWindowIsOnscreen === true || row.kCGWindowIsOnscreen === 1,
      layer: row.kCGWindowLayer,
      alpha: row.kCGWindowAlpha,
      bounds: row.kCGWindowBounds,
    })),
);
