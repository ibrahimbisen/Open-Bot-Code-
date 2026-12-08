# Live editor

The document editor of the Cloud Sync Mac app, built and unchanged. CodeBot and the Mac app must use
the same build, because both merge one Yjs document.

- Source: `App/Resources/live-editor.{html,js,css}` of the Cloud Sync repository, built by
  `tools/live-editor/build.mjs` from `tools/live-editor/src`.
- Versions from `tools/live-editor/package.json`: Tiptap 2.27.3, `y-prosemirror` 1.3.7, `yjs` 13.6.33,
  esbuild 0.28.2. The exact versions of all bundled packages are in `LICENSES.txt`.
- Licences: all bundled packages use the MIT licence. `LICENSES.txt` has their notices. The Tiptap
  npm packages have no licence file; their text is from the Tiptap repository (`LICENSE.md`, branch `main`).
- Do not edit or format these files. To update them, build the editor in the Cloud Sync repository and
  copy the three files. Update the versions, the notices and these SHA-256 values:

| File | SHA-256 |
| --- | --- |
| `live-editor.html` | `e40cb9a0c0d0ec0e76c717a591364455e0bd190e5a4c2c4f7fca9b79864c0860` |
| `live-editor.js` | `90536edbad233da18a6c395284cdcca09012d88375302802c7a7cb8d667b9c5c` |
| `live-editor.css` | `7f1e60743547e04b38c65f492105761682715380fe9dd9092602aa8140cace4d` |
