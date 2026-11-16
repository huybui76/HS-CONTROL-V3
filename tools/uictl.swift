import Cocoa

// Minimal CGEvent driver: key, click, drag, move.
// usage: uictl key <keycode|space|home|left|right|esc> [cmd|shift|alt|ctrl]
//        uictl click <x> <y> [count]
//        uictl drag <x1> <y1> <x2> <y2> [steps]
//        uictl move <x> <y>

func post(_ e: CGEvent?) { e?.post(tap: .cghidEventTap) }

let keyMap: [String: CGKeyCode] = [
  "space": 49, "home": 115, "end": 119, "left": 123, "right": 124,
  "up": 126, "down": 125, "esc": 53, "delete": 51, "return": 36, "tab": 48,
  "a": 0, "c": 8, "s": 1, "v": 9, "z": 6, "y": 16, "n": 45, "o": 31, "f": 3, "r": 15,
  "1": 18, "2": 19, "3": 20, "0": 29, "4": 21, "5": 23, "6": 22,
  "7": 26, "8": 28, "9": 25,
  "plus": 24, "minus": 27, "equal": 24
]

let args = CommandLine.arguments
guard args.count >= 2 else { print("usage"); exit(2) }

switch args[1] {
case "key":
  guard args.count >= 3, let kc = keyMap[args[2].lowercased()] else { print("bad key"); exit(2) }
  let mods = args.count >= 4 ? args[3].lowercased() : ""
  var flags: CGEventFlags = []
  if mods.contains("cmd") { flags.insert(.maskCommand) }
  if mods.contains("shift") { flags.insert(.maskShift) }
  if mods.contains("alt") { flags.insert(.maskAlternate) }
  if mods.contains("ctrl") { flags.insert(.maskControl) }
  let src = CGEventSource(stateID: .hidSystemState)
  let down = CGEvent(keyboardEventSource: src, virtualKey: kc, keyDown: true)
  down?.flags = flags
  post(down)
  usleep(25_000)
  let up = CGEvent(keyboardEventSource: src, virtualKey: kc, keyDown: false)
  up?.flags = flags
  post(up)
  usleep(10_000)
  print("key \(args[2]) \(mods) sent")
case "click":
  guard args.count >= 4, let x = Double(args[2]), let y = Double(args[3]) else { exit(2) }
  let n = args.count >= 5 ? Int(args[4]) ?? 1 : 1
  let p = CGPoint(x: x, y: y)
  // Optional fifth argument: shift / cmd / alt, so a modifier-click can be
  // reproduced the way an operator performs it.
  var flags: CGEventFlags = []
  if args.count >= 6 {
    if args[5].contains("shift") { flags.insert(.maskShift) }
    if args[5].contains("cmd") { flags.insert(.maskCommand) }
    if args[5].contains("alt") { flags.insert(.maskAlternate) }
  }
  if !flags.isEmpty {
    let md = CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: true)
    md?.flags = flags
  }
  for i in 1...max(1, n) {
    let d = CGEvent(mouseEventSource: nil, mouseType: .leftMouseDown, mouseCursorPosition: p, mouseButton: .left)
    d?.flags = flags
    d?.setIntegerValueField(.mouseEventClickState, value: Int64(i))
    post(d)
    usleep(30_000)
    let u = CGEvent(mouseEventSource: nil, mouseType: .leftMouseUp, mouseCursorPosition: p, mouseButton: .left)
    u?.setIntegerValueField(.mouseEventClickState, value: Int64(i))
    post(u)
    usleep(60_000)
  }
  print("click \(x),\(y) x\(n)")
case "rclick":
  guard args.count >= 4, let x = Double(args[2]), let y = Double(args[3]) else { exit(2) }
  let p = CGPoint(x: x, y: y)
  post(CGEvent(mouseEventSource: nil, mouseType: .rightMouseDown, mouseCursorPosition: p, mouseButton: .right))
  usleep(60_000)
  post(CGEvent(mouseEventSource: nil, mouseType: .rightMouseUp, mouseCursorPosition: p, mouseButton: .right))
  print("rclick \(x),\(y)")
case "type":
  let text = CommandLine.arguments.dropFirst(2).joined(separator: " ")
  let src = CGEventSource(stateID: .hidSystemState)
  for ch in text.unicodeScalars {
    var u = UniChar(ch.value)
    let d = CGEvent(keyboardEventSource: src, virtualKey: 0, keyDown: true)
    d?.keyboardSetUnicodeString(stringLength: 1, unicodeString: &u)
    post(d); usleep(8_000)
    let up = CGEvent(keyboardEventSource: src, virtualKey: 0, keyDown: false)
    up?.keyboardSetUnicodeString(stringLength: 1, unicodeString: &u)
    post(up); usleep(8_000)
  }
  print("typed \(text)")
case "move":
  guard args.count >= 4, let x = Double(args[2]), let y = Double(args[3]) else { exit(2) }
  let m = CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: CGPoint(x: x, y: y), mouseButton: .left)
  post(m); usleep(20_000)
  print("move \(x),\(y)")
case "scroll":
  // uictl scroll <x> <y> <lines> : positive scrolls up (zoom in with cmd held)
  guard args.count >= 5, let x = Double(args[2]), let y = Double(args[3]),
        let lines = Int32(args[4]) else { exit(2) }
  let p = CGPoint(x: x, y: y)
  post(CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: p, mouseButton: .left))
  usleep(50_000)
  let src = CGEventSource(stateID: .hidSystemState)
  let e = CGEvent(scrollWheelEvent2Source: src, units: .line, wheelCount: 1, wheel1: lines, wheel2: 0, wheel3: 0)
  e?.location = p
  if args.count >= 6 {
    if args[5].contains("cmd") { e?.flags.insert(.maskCommand) }
    if args[5].contains("shift") { e?.flags.insert(.maskShift) }
    if args[5].contains("alt") { e?.flags.insert(.maskAlternate) }
  }
  post(e)
  usleep(30_000)
  print("scroll \(lines) at \(x),\(y)")
case "drag":
  guard args.count >= 6, let x1 = Double(args[2]), let y1 = Double(args[3]),
        let x2 = Double(args[4]), let y2 = Double(args[5]) else { exit(2) }
  let steps = args.count >= 7 ? Int(args[6]) ?? 20 : 20
  let a = CGPoint(x: x1, y: y1), b = CGPoint(x: x2, y: y2)
  post(CGEvent(mouseEventSource: nil, mouseType: .mouseMoved, mouseCursorPosition: a, mouseButton: .left)); usleep(60_000)
  post(CGEvent(mouseEventSource: nil, mouseType: .leftMouseDown, mouseCursorPosition: a, mouseButton: .left)); usleep(80_000)
  for i in 1...steps {
    let t = Double(i)/Double(steps)
    let p = CGPoint(x: a.x + (b.x-a.x)*t, y: a.y + (b.y-a.y)*t)
    post(CGEvent(mouseEventSource: nil, mouseType: .leftMouseDragged, mouseCursorPosition: p, mouseButton: .left))
    usleep(12_000)
  }
  post(CGEvent(mouseEventSource: nil, mouseType: .leftMouseUp, mouseCursorPosition: b, mouseButton: .left))
  print("drag \(x1),\(y1) -> \(x2),\(y2)")
default: print("unknown cmd"); exit(2)
}
