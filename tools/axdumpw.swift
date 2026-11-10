import Cocoa
import ApplicationServices
func attr(_ el: AXUIElement, _ n: String) -> AnyObject? {
  var v: AnyObject?; return AXUIElementCopyAttributeValue(el, n as CFString, &v) == .success ? v : nil }
func s(_ el: AXUIElement, _ n: String) -> String {
  if let v = attr(el,n) as? String { return v }; if let n = attr(el,n) as? NSNumber { return n.stringValue }; return "" }
let a = CommandLine.arguments
guard a.count >= 3, let pid = pid_t(a[1]), let widx = Int(a[2]) else { print("usage: axdumpw <pid> <windowIndex> [filter]"); exit(2) }
let filter = a.count >= 4 ? a[3].lowercased() : ""
let app = AXUIElementCreateApplication(pid)
guard let ws = attr(app, kAXWindowsAttribute) as? [AXUIElement], widx < ws.count else { print("bad window index"); exit(1) }
var out: [String] = []
func walk(_ el: AXUIElement, _ p: String, _ d: Int) {
  if d > 40 { return }
  let line = "\(p)|\(s(el,kAXRoleAttribute))|t=\(s(el,kAXTitleAttribute))|v=\(s(el,kAXValueAttribute))|d=\(s(el,kAXDescriptionAttribute))"
  if filter.isEmpty || line.lowercased().contains(filter) { out.append(line) }
  if let ks = attr(el, kAXChildrenAttribute) as? [AXUIElement] { for (i,k) in ks.enumerated() { walk(k,"\(p)/\(i)",d+1) } }
}
walk(ws[widx], "", 0)
print(out.joined(separator: "\n"))
