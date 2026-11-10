import Cocoa
let opts = CGWindowListOption(arrayLiteral: .optionAll)
if let arr = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) as? [[String: Any]] {
  for w in arr {
    let pid = w[kCGWindowOwnerPID as String] as? Int ?? -1
    guard pid == Int(CommandLine.arguments[1]) ?? -1 else { continue }
    let wid = w[kCGWindowNumber as String] as? Int ?? -1
    let layer = w[kCGWindowLayer as String] as? Int ?? -2
    let name = w[kCGWindowName as String] as? String ?? ""
    let b = w[kCGWindowBounds as String] as? [String: Any] ?? [:]
    let x = b["X"] as? Double ?? 0, y = b["Y"] as? Double ?? 0
    let ww = b["Width"] as? Double ?? 0, hh = b["Height"] as? Double ?? 0
    let on = w[kCGWindowIsOnscreen as String] as? Bool ?? false
    print("wid=\(wid) layer=\(layer) onscreen=\(on) \(Int(x)),\(Int(y)) \(Int(ww))x\(Int(hh)) name=\(name)")
  }
}
