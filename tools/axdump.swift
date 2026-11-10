import Cocoa
import ApplicationServices

func attr(_ el: AXUIElement, _ name: String) -> AnyObject? {
  var v: AnyObject?
  return AXUIElementCopyAttributeValue(el, name as CFString, &v) == .success ? v : nil
}
func s(_ el: AXUIElement, _ name: String) -> String {
  if let v = attr(el, name) as? String { return v }
  if let n = attr(el, name) as? NSNumber { return n.stringValue }
  return ""
}
func frame(_ el: AXUIElement) -> String {
  var p = CGPoint.zero, sz = CGSize.zero
  var hasP = false, hasS = false
  if let v = attr(el, kAXPositionAttribute) { AXValueGetValue(v as! AXValue, .cgPoint, &p); hasP = true }
  if let v = attr(el, kAXSizeAttribute) { AXValueGetValue(v as! AXValue, .cgSize, &sz); hasS = true }
  if !hasP || !hasS { return "" }
  let cx = Int(p.x + sz.width/2), cy = Int(p.y + sz.height/2)
  return " @\(Int(p.x)),\(Int(p.y)) \(Int(sz.width))x\(Int(sz.height)) c=\(cx),\(cy)"
}

let args = CommandLine.arguments
guard args.count >= 2, let pid = pid_t(args[1]) else { print("usage: axdump <pid> [maxdepth] [filter]"); exit(2) }
let maxDepth = args.count >= 3 ? (Int(args[2]) ?? 40) : 40
let filter = args.count >= 4 ? args[3].lowercased() : ""

let app = AXUIElementCreateApplication(pid)
guard let windows = attr(app, kAXWindowsAttribute) as? [AXUIElement] else { print("NO WINDOWS"); exit(1) }
let want = args.count >= 5 ? args[4] : "main"
var win: AXUIElement? = nil
for w in windows {
  let t = s(w, kAXTitleAttribute)
  let isMini = t.contains("Mini")
  if (want == "mini") == isMini { win = w; break }
}
guard let win = win else { print("NO MATCHING WINDOW"); exit(1) }
var out: [String] = []
func walk(_ el: AXUIElement, _ path: String, _ depth: Int) {
  if depth > maxDepth { return }
  let role = s(el, kAXRoleAttribute)
  let title = s(el, kAXTitleAttribute)
  let value = s(el, kAXValueAttribute)
  let desc = s(el, kAXDescriptionAttribute)
  let line = "\(path)|\(role)|t=\(title)|v=\(value)|d=\(desc)\(frame(el))"
  if filter.isEmpty || line.lowercased().contains(filter) { out.append(line) }
  guard let kids = attr(el, kAXChildrenAttribute) as? [AXUIElement] else { return }
  for (i, k) in kids.enumerated() { walk(k, "\(path)/\(i)", depth+1) }
}
walk(win, "", 0)
print(out.joined(separator: "\n"))
