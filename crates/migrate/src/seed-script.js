(() => {
  const origins = __ORIGINS__;
  if (!origins.includes(window.location.origin)) return;
  const migrationId = __MIGRATION_ID__;
  const mark = __MARK__;
  const localDone = __LOCAL_DONE__;
  const backdrops = __BACKDROPS__;
  const items = __ITEMS__;
  const report = {
    id: migrationId,
    added: 0,
    kept: 0,
    failed: 0,
    failedKeys: [],
    backdropsAdded: 0,
    backdropsKept: 0,
    backdropFailures: 0,
    alreadySeeded: false,
    localSeeded: false,
  };
  const internals = window.__TAURI_INTERNALS__;
  const invoke = (command, args) =>
    internals && typeof internals.invoke === "function"
      ? internals.invoke(command, args)
      : Promise.reject(new Error("no Tauri bridge"));
  let storage = null;
  try {
    storage = window.localStorage;
  } catch {
    storage = null;
  }
  const seedLocal = () => {
    if (storage.getItem(mark) === migrationId) {
      report.alreadySeeded = true;
      report.localSeeded = true;
      return;
    }
    for (const [key, value] of items) {
      try {
        if (storage.getItem(key) === null) {
          storage.setItem(key, value);
          report.added += 1;
        } else {
          report.kept += 1;
        }
      } catch {
        report.failed += 1;
        report.failedKeys.push(key);
      }
    }
    try {
      storage.setItem(mark, migrationId);
      report.localSeeded = true;
    } catch {
      report.failed += 1;
    }
  };
  if (!localDone && storage) {
    try {
      seedLocal();
    } catch {
      report.localSeeded = false;
    }
  }
  const request = (value) =>
    new Promise((resolve, reject) => {
      value.onsuccess = () => resolve(value.result);
      value.onerror = () => reject(value.error);
    });
  const seedBackdrops = async () => {
    if (backdrops.length === 0 || !window.indexedDB) return;
    const database = await new Promise((resolve, reject) => {
      const open = window.indexedDB.open("codebot-backdrops", 1);
      open.onupgradeneeded = () => {
        if (!open.result.objectStoreNames.contains("backdrops")) open.result.createObjectStore("backdrops", { keyPath: "id" });
      };
      open.onsuccess = () => resolve(open.result);
      open.onerror = () => reject(open.error);
    });
    try {
      for (const entry of backdrops) {
        try {
          const existing = await request(database.transaction("backdrops", "readonly").objectStore("backdrops").get(entry.id));
          if (existing) {
            report.backdropsKept += 1;
            continue;
          }
          const bytes = await invoke(__BACKDROP_COMMAND__, { id: entry.id });
          const blob = new Blob([bytes], { type: entry.mimeType });
          const record = { id: entry.id, name: entry.name, kind: entry.kind, mimeType: entry.mimeType, blob, createdAt: entry.createdAt };
          await request(database.transaction("backdrops", "readwrite").objectStore("backdrops").put(record));
          report.backdropsAdded += 1;
        } catch {
          report.backdropFailures += 1;
        }
      }
    } finally {
      database.close();
    }
    if (report.backdropsAdded > 0 && "BroadcastChannel" in window) {
      const channel = new BroadcastChannel("codebot:custom-backdrops");
      channel.postMessage("changed");
      channel.close();
    }
  };
  seedBackdrops()
    .catch(() => {
      report.backdropFailures = Math.max(report.backdropFailures, 1);
    })
    .finally(() => {
      invoke(__SEEDED_COMMAND__, { report }).catch(() => undefined);
    });
})();
