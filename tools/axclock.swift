import Cocoa
import ApplicationServices

func attr(_ el: AXUIElement, _ n: String) -> AnyObject? {
  var v: AnyObject?
  return AXUIElementCopyAttributeValue(el, n as CFString, &v) == .success ? v : nil
}
func val(_ el: AXUIElement, _ n: String) -> String { (attr(el, n) as? String) ?? "" }

let a = CommandLine.arguments
guard a.count >= 4, let pid = pid_t(a[1]) else { print("usage: axclock <pid> <path a/b/c> <seconds> [hz]"); exit(2) }
let targetPath = a[2].split(separator: "/").map { Int($0)! }
let seconds = Double(a[3]) ?? 10
let hz = a.count >= 5 ? Double(a[4])! : 10.0
let fps = a.count >= 6 ? Double(a[5])! : 30.0

let app = AXUIElementCreateApplication(pid)
guard let wins = attr(app, kAXWindowsAttribute) as? [AXUIElement], let w = wins.first else { exit(1) }
var node = w
for i in targetPath {
  guard let kids = attr(node, kAXChildrenAttribute) as? [AXUIElement], i < kids.count else { print("BAD PATH"); exit(1) }
  node = kids[i]
}

var prevFrames = -1.0
var jitter: [Double] = []
var lastChangeT: Double? = nil
let t0 = DispatchTime.now().uptimeNanoseconds
var samples: [(Double, Double, String)] = []

while true {
  let now = Double(DispatchTime.now().uptimeNanoseconds - t0) / 1e9
  if now > seconds { break }
  let text = val(node, kAXValueAttribute)
  let parts = text.split(separator: ":").map { Double($0) ?? 0 }
  var frames = -1.0
  if parts.count == 4 { frames = ((parts[0]*60 + parts[1])*60 + parts[2])*fps + parts[3] }
  if frames >= 0, prevFrames >= 0, frames != prevFrames {
    if let lt = lastChangeT { jitter.append(now - lt) }
    lastChangeT = now
    prevFrames = frames
  } else if frames >= 0 && prevFrames < 0 { prevFrames = frames }
  samples.append((now, frames, text))
  usleep(useconds_t(1_000_000.0/hz))
}
let dts = jitter
if dts.isEmpty { print("no frame changes observed"); exit(0) }
let mean = dts.reduce(0,+)/Double(dts.count)
let sd = sqrt(dts.map { ($0-mean)*($0-mean) }.reduce(0,+)/Double(dts.count))
print("samples=\(samples.count) frameChanges=\(dts.count)")
print(String(format: "interval mean=%.4f ms  sd=%.3f ms  min=%.3f  max=%.3f",
             mean*1000, sd*1000,
             (dts.min() ?? 0)*1000, (dts.max() ?? 0)*1000))
print(String(format: "jitter p95=%.3f ms", dts.sorted()[Int(Double(dts.count)*0.95)]*1000))
if let first = samples.first(where: {$0.1 >= 0}), let last = samples.last(where: {$0.1 >= 0}) {
  let df = last.1 - first.1
  let dt = last.0 - first.0
  print(String(format: "wall=%.3fs  frames=%.0f  observedFPS=%.4f", dt, df, df/dt))
}
