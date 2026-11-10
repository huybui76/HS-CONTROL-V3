import Cocoa
import ApplicationServices
func attr(_ el: AXUIElement, _ n: String) -> AnyObject? {
  var v: AnyObject?; return AXUIElementCopyAttributeValue(el, n as CFString, &v) == .success ? v : nil }
func kidsOf(_ el: AXUIElement) -> [AXUIElement] { (attr(el, kAXChildrenAttribute) as? [AXUIElement]) ?? [] }
let a = CommandLine.arguments
guard a.count >= 5, let pid = pid_t(a[1]) else { print("usage: axset <pid> <path e.g. /0/0/1> <attr> <value>"); exit(2) }
let app = AXUIElementCreateApplication(pid)
guard let ws = attr(app, kAXWindowsAttribute) as? [AXUIElement], let w = ws.first else { exit(1) }
var node = w
for part in a[2].split(separator: "/") where !part.isEmpty {
  let i = Int(part)!
  let k = kidsOf(node)
  guard i < k.count else { print("path out of range at \(i)"); exit(1) }
  node = k[i]
}
let attrName = a[3]
let value = a.dropFirst(4).joined(separator: " ")
let r = AXUIElementSetAttributeValue(node, attrName as CFString, value as CFString)
print("set \(attrName)=\(value) -> \(r.rawValue) (0=success)")
