// Hands `slack://` links to Ruck on a Mac.
//
// macOS gives a scheme to the app that ran last, among those that name it in Info.plist. So Ruck
// does not name it. This little app does, and it gets on the computer only when the user gives the
// links to Ruck. `package` puts it in Ruck.app, and `desktop/links.rs` runs it.
//
//   links status           prints the path of the app that has the links
//   links take             takes them, and prints the path of the app that had them
//   links give [PATH]      gives them back to that app, if Ruck still has them

import AppKit

let probe = URL(string: "slack://")!
let me = Bundle.main.bundleURL.standardizedFileURL
let space = NSWorkspace.shared

func holder() -> URL? {
  space.urlForApplication(toOpen: probe)?.standardizedFileURL
}

func fail(_ text: String) -> Never {
  FileHandle.standardError.write(Data((text + "\n").utf8))
  exit(1)
}

/// Makes an app the one for the links, and waits until macOS did it.
func choose(_ app: URL) {
  var problem: Error?
  var done = false
  space.setDefaultApplication(at: app, toOpenURLsWithScheme: "slack") {
    problem = $0
    done = true
  }
  let end = Date(timeIntervalSinceNow: 60)
  while !done && Date() < end {
    RunLoop.main.run(mode: .default, before: Date(timeIntervalSinceNow: 0.05))
  }
  if let problem { fail(problem.localizedDescription) }
  if !done { fail("macOS did not answer") }
}

/// Runs where macOS starts the app for a link.
final class Porter: NSObject, NSApplicationDelegate {
  func application(_ app: NSApplication, open urls: [URL]) {
    let taut = space.urlForApplication(withBundleIdentifier: "app.taut.native")
    // The user can delete Ruck while it has the links.
    let others = space.urlsForApplications(toOpen: probe).filter { $0.standardizedFileURL != me }
    guard let next = taut ?? others.first else { return app.terminate(nil) }
    space.open(urls, withApplicationAt: next, configuration: .init()) { _, _ in
      DispatchQueue.main.async { app.terminate(nil) }
    }
  }
}

let words = CommandLine.arguments.dropFirst()
switch words.first {
case "status":
  print(holder()?.path ?? "")
case "take":
  let before = holder()
  let status = LSRegisterURL(me as CFURL, true)
  if status != noErr { fail("macOS does not take the helper app (\(status))") }
  choose(me)
  print(before == me ? "" : before?.path ?? "")
case "give":
  if holder() == me, let path = words.dropFirst().first, !path.isEmpty {
    choose(URL(fileURLWithPath: path))
  }
default:
  let app = NSApplication.shared
  let porter = Porter()
  app.delegate = porter
  // Without a link, there is nothing to do.
  DispatchQueue.main.asyncAfter(deadline: .now() + 20) { app.terminate(nil) }
  app.run()
}
