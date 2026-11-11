import Cocoa
import ApplicationServices

func attr(_ el: AXUIElement, _ n: String) -> AnyObject? {
  var v: AnyObject?; return AXUIElementCopyAttributeValue(el, n as CFString, &v) == .success ? v : nil }
func str(_ el: AXUIElement, _ n: String) -> String {
  if let s = attr(el,n) as? String { return s }
  if let n = attr(el,n) as? NSNumber { return n.stringValue }
  return "" }
func kids(_ el: AXUIElement) -> [AXUIElement] { (attr(el,kAXChildrenAttribute) as? [AXUIElement]) ?? [] }

let a = CommandLine.arguments
guard a.count >= 3, let pid = pid_t(a[1]) else { print("usage: axpress <pid> <titleMatch>"); exit(2) }
let want = a[2].lowercased()
let app = AXUIElementCreateApplication(pid)
guard let ws = attr(app, kAXWindowsAttribute) as? [AXUIElement] else { print("no windows"); exit(1) }
// optional 4th arg: window title substring (defaults to the first window)
let winWant = a.count >= 4 ? a[3].lowercased() : ""
let w = ws.first(where: { winWant.isEmpty || str($0, kAXTitleAttribute).lowercased().contains(winWant) }) ?? ws[0]

var found: AXUIElement?
func walk(_ el: AXUIElement, _ d: Int) {
  if d > 60 || found != nil { return }
  let role = str(el, kAXRoleAttribute)
  let title = str(el, kAXTitleAttribute)
  if role == "AXButton" && title.lowercased().contains(want) { found = el; return }
  for k in kids(el) { walk(k, d+1) }
}
walk(w, 0)
guard let b = found else { print("NOT FOUND: \(want)"); exit(3) }
let r = AXUIElementPerformAction(b, kAXPressAction as CFString)
print("pressed '\(str(b,kAXTitleAttribute))' -> \(r.rawValue) (0=success)")
