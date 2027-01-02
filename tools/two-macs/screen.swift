// Eyes and hands for an agent that plays a person in "HyperIdle Development", and in no other app.
//
//     swiftc -O -o target/screen tools/two-macs/screen.swift
//     target/screen look <file.png>         a picture of the app; its pixels are the coordinates below
//     target/screen click <x> <y>           also: double, right, point (only moves there)
//     target/screen drag <x> <y> <x> <y>
//     target/screen scroll <x> <y> <lines>  below zero scrolls down
//     target/screen type <text>
//     target/screen key <cmd+shift+k>       letters, digits, return tab space delete escape left right up down
//     target/screen check                   what macOS allows
//
// The app that runs the agent needs Screen Recording and Accessibility. Every command brings the
// app to the front and ends with an error when another app's window is where it would press.
import Cocoa

let id = "com.hyperidle.native.development"
let args = Array(CommandLine.arguments.dropFirst())
let kept = NSTemporaryDirectory() + "hyperidle-screen-origin"

func fail(_ why: String) -> Never {
    FileHandle.standardError.write(Data((why + "\n").utf8))
    exit(1)
}

if args.first == "check" {
    print("sees the screen: \(CGPreflightScreenCaptureAccess()), may press and type: \(CGPreflightPostEventAccess())")
    exit(0)
}
let apps = NSRunningApplication.runningApplications(withBundleIdentifier: id)
if apps.isEmpty { fail("HyperIdle Development does not run") }
let pids = Set(apps.map { $0.processIdentifier })

// Front to back. Layer 25 and up is the menu bar and what hangs over everything.
func windows() -> [(pid: pid_t, at: CGRect)] {
    let all = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]] ?? []
    return all.compactMap { w in
        guard let pid = w[kCGWindowOwnerPID as String] as? pid_t, (w[kCGWindowAlpha as String] as? Double ?? 1) > 0,
              let bounds = w[kCGWindowBounds as String] as? NSDictionary, let at = CGRect(dictionaryRepresentation: bounds),
              pids.contains(pid) || (w[kCGWindowLayer as String] as? Int ?? 0) < 25 else { return nil }
        return (pid, at)
    }
}

func front() {
    for _ in 0..<20 {
        if let now = NSWorkspace.shared.frontmostApplication, pids.contains(now.processIdentifier) { return }
        let open = Process()
        open.executableURL = URL(fileURLWithPath: "/usr/bin/open")
        open.arguments = ["-b", id]
        try? open.run()
        open.waitUntilExit()
        RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.25))
    }
    fail("The app does not come to the front")
}

func number(_ i: Int) -> Double {
    guard i < args.count, let n = Double(args[i]) else { fail("A number is missing") }
    return n
}

func point(_ i: Int) -> CGPoint {
    guard let text = try? String(contentsOfFile: kept, encoding: .utf8) else { fail("Look first") }
    let origin = NSPointFromString(text)
    let at = CGPoint(x: origin.x + number(i), y: origin.y + number(i + 1))
    guard let top = windows().first(where: { $0.at.contains(at) }), pids.contains(top.pid) else {
        fail("Another app, or nothing, is at that place")
    }
    return at
}

func mouse(_ type: CGEventType, _ at: CGPoint, _ button: CGMouseButton = .left, _ count: Int64 = 1) {
    let event = CGEvent(mouseEventSource: nil, mouseType: type, mouseCursorPosition: at, mouseButton: button)!
    event.setIntegerValueField(.mouseEventClickState, value: count)
    event.post(tap: .cghidEventTap)
    usleep(40_000)
}

func press(_ code: CGKeyCode, _ flags: CGEventFlags, _ text: String? = nil) {
    for down in [true, false] {
        let event = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: down)!
        event.flags = flags
        if let text { event.keyboardSetUnicodeString(stringLength: text.utf16.count, unicodeString: Array(text.utf16)) }
        event.post(tap: .cghidEventTap)
        usleep(12_000)
    }
}

front()
if args.first != "look", !CGPreflightPostEventAccess() { fail("macOS does not let this agent press or type: Accessibility is off") }
switch args.first {
case "look":
    guard args.count > 1 else { fail("Name a file") }
    let all = windows().filter { pids.contains($0.pid) && $0.at.minY > 24 }.map { $0.at }
    guard let first = all.first else { fail("The app has no window") }
    let whole = all.reduce(first) { $0.union($1) }.integral
    let shot = Process()
    shot.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
    shot.arguments = ["-x", "-R\(Int(whole.minX)),\(Int(whole.minY)),\(Int(whole.width)),\(Int(whole.height))", args[1]]
    try! shot.run()
    shot.waitUntilExit()
    // One pixel for one point, so that a place in the picture is a place on the screen.
    let small = Process()
    small.executableURL = URL(fileURLWithPath: "/usr/bin/sips")
    small.arguments = ["-z", "\(Int(whole.height))", "\(Int(whole.width))", args[1]]
    small.standardOutput = FileHandle.nullDevice
    try! small.run()
    small.waitUntilExit()
    guard shot.terminationStatus == 0, small.terminationStatus == 0 else { fail("No picture") }
    try! NSStringFromPoint(whole.origin).write(toFile: kept, atomically: true, encoding: .utf8)
    print("\(Int(whole.width)) x \(Int(whole.height))")
case "point":
    mouse(.mouseMoved, point(1))
case "click", "double", "right":
    let at = point(1), right = args[0] == "right"
    mouse(.mouseMoved, at)
    for count in 1...(args[0] == "double" ? 2 : 1) {
        mouse(right ? .rightMouseDown : .leftMouseDown, at, right ? .right : .left, Int64(count))
        mouse(right ? .rightMouseUp : .leftMouseUp, at, right ? .right : .left, Int64(count))
    }
case "drag":
    let from = point(1), to = point(3)
    mouse(.mouseMoved, from)
    mouse(.leftMouseDown, from)
    for step in 1...20 {
        let part = Double(step) / 20
        mouse(.leftMouseDragged, CGPoint(x: from.x + (to.x - from.x) * part, y: from.y + (to.y - from.y) * part))
    }
    mouse(.leftMouseUp, to)
case "scroll":
    mouse(.mouseMoved, point(1))
    let event = CGEvent(scrollWheelEvent2Source: nil, units: .line, wheelCount: 1, wheel1: Int32(number(3)), wheel2: 0, wheel3: 0)!
    event.post(tap: .cghidEventTap)
case "type":
    guard args.count > 1 else { fail("Nothing to type") }
    for letter in args[1] { press(0, [], String(letter)) }
case "key":
    guard args.count > 1 else { fail("Name a key") }
    var flags: CGEventFlags = []
    var parts = args[1].lowercased().split(separator: "+").map(String.init)
    let last = parts.removeLast()
    for part in parts {
        switch part {
        case "cmd": flags.insert(.maskCommand)
        case "shift": flags.insert(.maskShift)
        case "alt": flags.insert(.maskAlternate)
        case "ctrl": flags.insert(.maskControl)
        default: fail("Unknown key \(part)")
        }
    }
    let named: [String: CGKeyCode] = ["return": 36, "tab": 48, "space": 49, "delete": 51, "escape": 53,
                                      "left": 123, "right": 124, "down": 125, "up": 126]
    let letters = Array("asdfhgzxcv"), more: [Character: CGKeyCode] = [
        "b": 11, "q": 12, "w": 13, "e": 14, "r": 15, "y": 16, "t": 17, "1": 18, "2": 19, "3": 20, "4": 21, "6": 22,
        "5": 23, "9": 25, "7": 26, "8": 28, "0": 29, "o": 31, "u": 32, "i": 34, "p": 35, "l": 37, "j": 38, "k": 40,
        "n": 45, "m": 46, ",": 43, "/": 44, ".": 47]
    if let code = named[last] {
        press(code, flags)
    } else if last.count == 1, let code = letters.firstIndex(of: last.first!).map({ CGKeyCode($0) }) ?? more[last.first!] {
        press(code, flags, last)
    } else {
        fail("Unknown key \(last)")
    }
default:
    fail("look, click, double, right, point, drag, scroll, type, key or check")
}
