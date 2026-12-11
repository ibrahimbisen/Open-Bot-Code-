import AppKit
import Foundation
import UniformTypeIdentifiers
import WebKit

struct Options {
  var root = ""
  var page = "index.html?mode=mock"
  var drivers: [String] = []
  var inits: [String] = []
  var out = ""
  var width = 1200.0
  var height = 820.0
  var timeout = 600.0
  var transparent = false
  var dark = false
}

func parseOptions() -> Options {
  var options = Options()
  var args = Array(CommandLine.arguments.dropFirst())
  while !args.isEmpty {
    let key = args.removeFirst()
    let value = args.isEmpty ? "" : args.removeFirst()
    switch key {
    case "--root": options.root = value
    case "--page": options.page = value
    case "--driver": options.drivers.append(value)
    case "--init": options.inits.append(value)
    case "--out": options.out = value
    case "--width": options.width = Double(value) ?? options.width
    case "--height": options.height = Double(value) ?? options.height
    case "--timeout": options.timeout = Double(value) ?? options.timeout
    case "--transparent": options.transparent = value == "1"
    case "--appearance": options.dark = value == "dark"
    default:
      FileHandle.standardError.write("unknown option \(key)\n".data(using: .utf8)!)
      exit(2)
    }
  }
  if options.root.isEmpty || options.out.isEmpty {
    FileHandle.standardError.write("usage: wk-runner --root <dist> --out <dir> [--page <path?query>] [--driver <js>]...\n".data(using: .utf8)!)
    exit(2)
  }
  return options
}

let options = parseOptions()
let outDir = URL(fileURLWithPath: options.out, isDirectory: true)
try? FileManager.default.createDirectory(at: outDir, withIntermediateDirectories: true)
let logURL = outDir.appendingPathComponent("runner.log")
FileManager.default.createFile(atPath: logURL.path, contents: nil)
let logHandle = try! FileHandle(forWritingTo: logURL)

func log(_ text: String) {
  let line = "\(String(format: "%.3f", ProcessInfo.processInfo.systemUptime)) \(text)\n"
  logHandle.write(line.data(using: .utf8)!)
  FileHandle.standardError.write(line.data(using: .utf8)!)
}

/// The clipboard as it was before the first "paste" command: each item with the data of each of its types.
var savedPasteboard: [[(NSPasteboard.PasteboardType, Data)]]?

func savePasteboard() {
  if savedPasteboard != nil { return }
  savedPasteboard = (NSPasteboard.general.pasteboardItems ?? []).map { item in
    item.types.compactMap { type in item.data(forType: type).map { (type, $0) } }
  }
}

func restorePasteboard() {
  guard let saved = savedPasteboard else { return }
  savedPasteboard = nil
  let board = NSPasteboard.general
  board.clearContents()
  let items = saved.map { entries -> NSPasteboardItem in
    let item = NSPasteboardItem()
    for (type, data) in entries { item.setData(data, forType: type) }
    return item
  }
  if !items.isEmpty { board.writeObjects(items) }
}

func finish(_ code: Int32) {
  restorePasteboard()
  logHandle.synchronizeFile()
  exit(code)
}

func mimeType(for url: URL) -> String {
  switch url.pathExtension.lowercased() {
  case "html", "htm": return "text/html"
  case "js", "mjs": return "text/javascript"
  case "css": return "text/css"
  case "json", "map": return "application/json"
  case "wasm": return "application/wasm"
  case "svg": return "image/svg+xml"
  case "png": return "image/png"
  case "jpg", "jpeg": return "image/jpeg"
  case "gif": return "image/gif"
  case "webp": return "image/webp"
  case "ico": return "image/x-icon"
  case "woff": return "font/woff"
  case "woff2": return "font/woff2"
  case "ttf": return "font/ttf"
  case "otf": return "font/otf"
  case "mp3": return "audio/mpeg"
  case "wav": return "audio/wav"
  case "ogg": return "audio/ogg"
  case "mp4": return "video/mp4"
  case "webm": return "video/webm"
  case "txt": return "text/plain"
  default:
    return UTType(filenameExtension: url.pathExtension)?.preferredMIMEType ?? "application/octet-stream"
  }
}

final class AppScheme: NSObject, WKURLSchemeHandler {
  let root: URL

  init(root: URL) {
    self.root = root.standardizedFileURL
  }

  func webView(_ webView: WKWebView, start task: WKURLSchemeTask) {
    guard let url = task.request.url else { return }
    var path = url.path.removingPercentEncoding ?? url.path
    if path.isEmpty || path == "/" { path = "/index.html" }
    let file = root.appendingPathComponent(String(path.dropFirst())).standardizedFileURL
    guard file.path.hasPrefix(root.path), let data = try? Data(contentsOf: file) else {
      log("404 \(url.absoluteString)")
      let response = HTTPURLResponse(url: url, statusCode: 404, httpVersion: "HTTP/1.1", headerFields: ["Content-Type": "text/plain"])!
      task.didReceive(response)
      task.didReceive(Data())
      task.didFinish()
      return
    }
    let headers = [
      "Content-Type": mimeType(for: file),
      "Content-Length": String(data.count),
      "Access-Control-Allow-Origin": "*",
    ]
    let response = HTTPURLResponse(url: url, statusCode: 200, httpVersion: "HTTP/1.1", headerFields: headers)!
    task.didReceive(response)
    task.didReceive(data)
    task.didFinish()
  }

  func webView(_ webView: WKWebView, stop task: WKURLSchemeTask) {}
}

final class Runner: NSObject, WKScriptMessageHandlerWithReply, WKNavigationDelegate, WKUIDelegate {
  let window: NSWindow
  let webView: WKWebView
  var driversInjected = false

  init(window: NSWindow, webView: WKWebView) {
    self.window = window
    self.webView = webView
  }

  func userContentController(
    _ controller: WKUserContentController,
    didReceive message: WKScriptMessage,
    replyHandler: @escaping (Any?, String?) -> Void
  ) {
    guard let body = message.body as? [String: Any], let cmd = body["cmd"] as? String else {
      replyHandler(nil, "bad message")
      return
    }
    switch cmd {
    case "log":
      log("[page] \(body["text"] as? String ?? "")")
      replyHandler(true, nil)
    case "write":
      let name = sanitize(body["name"] as? String ?? "out.json")
      let text = body["text"] as? String ?? ""
      do {
        try text.write(to: outDir.appendingPathComponent(name), atomically: true, encoding: .utf8)
        replyHandler(name, nil)
      } catch {
        replyHandler(nil, "\(error)")
      }
    case "snapshot":
      snapshot(name: sanitize(body["name"] as? String ?? "shot"), body: body, reply: replyHandler)
    case "click":
      let x = body["x"] as? Double ?? 0
      let y = body["y"] as? Double ?? 0
      click(x: x, y: y, count: body["count"] as? Int ?? 1)
      replyHandler(true, nil)
    case "type":
      type(text: body["text"] as? String ?? "")
      replyHandler(true, nil)
    case "paste":
      // Puts one kind of data on the general pasteboard (the clipboard) and pastes it into the focused page element
      // as the Edit menu does. The first paste saves what the clipboard held; "restorePasteboard" (and a clean exit)
      // puts it back.
      let kind = body["kind"] as? String ?? "png"
      let path = body["path"] as? String ?? ""
      savePasteboard()
      let board = NSPasteboard.general
      board.clearContents()
      let url = URL(fileURLWithPath: path)
      switch kind {
      case "png":
        guard let data = try? Data(contentsOf: url) else { replyHandler(nil, "no file \(path)"); return }
        board.setData(data, forType: .png)
      case "screenshot":
        // What Cmd+Ctrl+Shift+4 puts on the clipboard: a PNG and the same picture as TIFF.
        guard let data = try? Data(contentsOf: url), let image = NSImage(data: data), let tiff = image.tiffRepresentation
        else { replyHandler(nil, "no image \(path)"); return }
        board.setData(data, forType: .png)
        board.setData(tiff, forType: .tiff)
      case "tiff":
        guard let data = try? Data(contentsOf: url), let image = NSImage(data: data), let tiff = image.tiffRepresentation
        else { replyHandler(nil, "no image \(path)"); return }
        board.setData(tiff, forType: .tiff)
      case "file":
        board.writeObjects([url as NSURL])
      default:
        replyHandler(nil, "unknown paste kind \(kind)"); return
      }
      window.makeKeyAndOrderFront(nil)
      window.makeFirstResponder(webView)
      let sent = NSApp.sendAction(#selector(NSText.paste(_:)), to: webView, from: nil)
      replyHandler(["sent": sent, "types": (board.types ?? []).map { $0.rawValue }], nil)
    case "restorePasteboard":
      restorePasteboard()
      replyHandler(true, nil)
    case "leave":
      let corner = NSPoint(x: 1, y: 1)
      if let up = mouse(.leftMouseUp, at: corner, count: 1) { webView.mouseUp(with: up) }
      replyHandler(true, nil)
    case "resize":
      let width = body["width"] as? Double ?? options.width
      let height = body["height"] as? Double ?? options.height
      var frame = window.frame
      frame.size = NSSize(width: width, height: height)
      window.setFrame(frame, display: true)
      replyHandler(["width": width, "height": height], nil)
    case "appearance":
      let dark = (body["dark"] as? Bool) ?? true
      webView.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
      window.appearance = webView.appearance
      replyHandler(dark, nil)
    case "done":
      let code = Int32(body["code"] as? Int ?? 0)
      log("done \(code)")
      replyHandler(true, nil)
      DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) { finish(code) }
    default:
      replyHandler(nil, "unknown command \(cmd)")
    }
  }

  func sanitize(_ name: String) -> String {
    let allowed = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "-_."))
    let cleaned = String(name.unicodeScalars.map { allowed.contains($0) ? Character($0) : "_" })
    return cleaned.hasPrefix(".") ? "_\(cleaned)" : cleaned
  }

  var eventNumber = 0

  func mouse(_ type: NSEvent.EventType, at point: NSPoint, count: Int) -> NSEvent? {
    eventNumber += 1
    return NSEvent.mouseEvent(
      with: type, location: point, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
      windowNumber: window.windowNumber, context: nil, eventNumber: eventNumber, clickCount: count,
      pressure: type == .leftMouseUp || type == .mouseMoved ? 0 : 1)
  }

  func click(x: Double, y: Double, count: Int) {
    let point = NSPoint(x: x, y: webView.bounds.height - y)
    if let moved = mouse(.mouseMoved, at: point, count: 0) { webView.mouseMoved(with: moved) }
    for click in 1...max(1, count) {
      if let down = mouse(.leftMouseDown, at: point, count: click) { webView.mouseDown(with: down) }
      if let up = mouse(.leftMouseUp, at: point, count: click) { webView.mouseUp(with: up) }
    }
  }

  func key(_ type: NSEvent.EventType, characters: String, keyCode: UInt16) -> NSEvent? {
    eventNumber += 1
    return NSEvent.keyEvent(
      with: type, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
      windowNumber: window.windowNumber, context: nil, characters: characters,
      charactersIgnoringModifiers: characters, isARepeat: false, keyCode: keyCode)
  }

  func type(text: String) {
    for character in text {
      let special: [Character: (String, UInt16)] = ["\n": ("\r", 36), "\t": ("\t", 48)]
      let (characters, keyCode) = special[character] ?? (String(character), 0)
      if let down = key(.keyDown, characters: characters, keyCode: keyCode) { webView.keyDown(with: down) }
      if let up = key(.keyUp, characters: characters, keyCode: keyCode) { webView.keyUp(with: up) }
    }
  }

  func snapshot(name: String, body: [String: Any], reply: @escaping (Any?, String?) -> Void) {
    let configuration = WKSnapshotConfiguration()
    configuration.afterScreenUpdates = true
    if let rect = body["rect"] as? [String: Double] {
      configuration.rect = CGRect(x: rect["x"] ?? 0, y: rect["y"] ?? 0, width: rect["width"] ?? 0, height: rect["height"] ?? 0)
    }
    webView.takeSnapshot(with: configuration) { image, error in
      guard let image, let cg = image.cgImage(forProposedRect: nil, context: nil, hints: nil) else {
        reply(nil, "snapshot failed: \(String(describing: error))")
        return
      }
      let rep = NSBitmapImageRep(cgImage: cg)
      guard let png = rep.representation(using: .png, properties: [:]) else {
        reply(nil, "png encoding failed")
        return
      }
      let file = outDir.appendingPathComponent(name.hasSuffix(".png") ? name : "\(name).png")
      do {
        try png.write(to: file)
        reply(["file": file.lastPathComponent, "width": cg.width, "height": cg.height], nil)
      } catch {
        reply(nil, "\(error)")
      }
    }
  }

  func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
    log("loaded \(webView.url?.absoluteString ?? "")")
    if driversInjected { return }
    driversInjected = true
    for path in options.drivers {
      guard let source = try? String(contentsOfFile: path, encoding: .utf8) else {
        log("driver missing \(path)")
        finish(4)
        return
      }
      webView.evaluateJavaScript("\(source)\n;undefined") { _, error in
        if let error { log("driver error \(path): \(error)") }
      }
    }
  }

  func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
    log("navigation failed \(error)")
  }

  func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
    log("provisional navigation failed \(error)")
  }

  func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
    log("web content process terminated")
    finish(5)
  }

  func webView(
    _ webView: WKWebView,
    decidePolicyFor navigationAction: WKNavigationAction,
    decisionHandler: @escaping (WKNavigationActionPolicy) -> Void
  ) {
    let scheme = navigationAction.request.url?.scheme ?? ""
    if scheme == "tauri" || scheme == "about" || scheme == "blob" || scheme == "data" {
      decisionHandler(.allow)
    } else {
      log("navigation blocked \(navigationAction.request.url?.absoluteString ?? "")")
      decisionHandler(.cancel)
    }
  }

  func webView(
    _ webView: WKWebView,
    createWebViewWith configuration: WKWebViewConfiguration,
    for navigationAction: WKNavigationAction,
    windowFeatures: WKWindowFeatures
  ) -> WKWebView? {
    log("window.open blocked \(navigationAction.request.url?.absoluteString ?? "")")
    return nil
  }

  func webView(
    _ webView: WKWebView,
    runJavaScriptAlertPanelWithMessage message: String,
    initiatedByFrame frame: WKFrameInfo,
    completionHandler: @escaping () -> Void
  ) {
    log("alert \(message)")
    completionHandler()
  }

  func webView(
    _ webView: WKWebView,
    runJavaScriptConfirmPanelWithMessage message: String,
    initiatedByFrame frame: WKFrameInfo,
    completionHandler: @escaping (Bool) -> Void
  ) {
    log("confirm \(message)")
    completionHandler(false)
  }

  func webView(
    _ webView: WKWebView,
    runOpenPanelWith parameters: WKOpenPanelParameters,
    initiatedByFrame frame: WKFrameInfo,
    completionHandler: @escaping ([URL]?) -> Void
  ) {
    log("open panel requested multiple=\(parameters.allowsMultipleSelection) directories=\(parameters.allowsDirectories)")
    completionHandler(nil)
  }
}

let pageErrorsScript = """
(() => {
  const post = (text) => {
    try { window.webkit.messageHandlers.runner.postMessage({ cmd: "log", text: String(text).slice(0, 2000) }); } catch {}
  };
  window.__runnerErrors = [];
  const record = (kind, text) => {
    window.__runnerErrors.push({ kind, text: String(text).slice(0, 2000), at: performance.now() });
    post(kind + ": " + text);
  };
  window.addEventListener("error", (event) => record("error", (event.error && event.error.stack) || event.message));
  window.addEventListener("unhandledrejection", (event) => record("unhandledrejection", (event.reason && event.reason.stack) || event.reason));
  const error = console.error.bind(console);
  console.error = (...args) => { record("console.error", args.map((a) => (a && a.stack) || a).join(" ")); error(...args); };
  const warn = console.warn.bind(console);
  console.warn = (...args) => { record("console.warn", args.map((a) => (a && a.stack) || a).join(" ")); warn(...args); };
  window.__runner = {
    host: "webkit",
    call: (message) => window.webkit.messageHandlers.runner.postMessage(message),
  };
})();
"""

let app = NSApplication.shared
app.setActivationPolicy(.prohibited)

let configuration = WKWebViewConfiguration()
configuration.websiteDataStore = .nonPersistent()
configuration.setURLSchemeHandler(AppScheme(root: URL(fileURLWithPath: options.root, isDirectory: true)), forURLScheme: "tauri")
let preferences = configuration.preferences
preferences.setValue(true, forKey: "allowsPictureInPictureMediaPlayback")
preferences.isElementFullscreenEnabled = true
preferences.setValue(true, forKey: "tabFocusesLinks")
preferences.setValue(true, forKey: "developerExtrasEnabled")
if #available(macOS 14.0, *) {
  preferences.inactiveSchedulingPolicy = .none
}
let controller = configuration.userContentController
controller.addUserScript(WKUserScript(source: pageErrorsScript, injectionTime: .atDocumentStart, forMainFrameOnly: true))
for path in options.inits {
  guard let source = try? String(contentsOfFile: path, encoding: .utf8) else {
    log("init script missing \(path)")
    exit(2)
  }
  controller.addUserScript(WKUserScript(source: source, injectionTime: .atDocumentStart, forMainFrameOnly: true))
}

let frame = NSRect(x: 0, y: 0, width: options.width, height: options.height)
let window = NSWindow(contentRect: frame, styleMask: [.borderless], backing: .buffered, defer: false)
window.isReleasedWhenClosed = false
window.alphaValue = 0
window.ignoresMouseEvents = true
window.hasShadow = false
window.collectionBehavior = [.transient, .ignoresCycle, .canJoinAllSpaces]
window.isExcludedFromWindowsMenu = true
window.appearance = NSAppearance(named: options.dark ? .darkAqua : .aqua)

let webView = WKWebView(frame: frame, configuration: configuration)
webView.autoresizingMask = [.width, .height]
webView.appearance = NSAppearance(named: options.dark ? .darkAqua : .aqua)
if options.transparent {
  webView.setValue(false, forKey: "drawsBackground")
}
if webView.responds(to: Selector(("_setWindowOcclusionDetectionEnabled:"))) {
  typealias Setter = @convention(c) (AnyObject, Selector, Bool) -> Void
  let selector = Selector(("_setWindowOcclusionDetectionEnabled:"))
  let setter = unsafeBitCast(webView.method(for: selector), to: Setter.self)
  setter(webView, selector, false)
  log("occlusion detection off")
} else {
  log("occlusion detection switch not found")
}
if #available(macOS 13.3, *) {
  webView.isInspectable = true
}
let runner = Runner(window: window, webView: webView)
controller.addScriptMessageHandler(runner, contentWorld: .page, name: "runner")
webView.navigationDelegate = runner
webView.uiDelegate = runner
window.contentView = webView
window.orderBack(nil)

DispatchQueue.main.asyncAfter(deadline: .now() + options.timeout) {
  log("timeout after \(options.timeout) s")
  finish(3)
}

let pageURL = URL(string: "tauri://localhost/\(options.page)")!
log("loading \(pageURL.absoluteString) size \(options.width)x\(options.height) scale \(window.backingScaleFactor)")
webView.load(URLRequest(url: pageURL))
app.run()
