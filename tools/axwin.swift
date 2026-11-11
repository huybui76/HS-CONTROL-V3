import Cocoa
import ApplicationServices
func attr(_ e: AXUIElement,_ n:String)->AnyObject?{var v:AnyObject?
  let r=AXUIElementCopyAttributeValue(e,n as CFString,&v); return r == .success ? v:nil}
func str(_ e: AXUIElement,_ n:String)->String{
  if let s=attr(e,n) as? String {return s}; if let x=attr(e,n) as? NSNumber{return x.stringValue}; return ""}
func kids(_ e: AXUIElement)->[AXUIElement]{(attr(e,kAXChildrenAttribute) as? [AXUIElement]) ?? []}
let a=CommandLine.arguments
guard a.count>=3, let pid=pid_t(a[1]) else { exit(2) }
let want=a[2].lowercased()
let app=AXUIElementCreateApplication(pid)
guard let ws=attr(app,kAXWindowsAttribute) as? [AXUIElement] else { exit(1) }
guard let w=ws.first(where:{ str($0,kAXTitleAttribute).lowercased().contains(want) }) else {
  print("no window matching \(want)"); exit(3) }
var out:[String]=[]
func walk(_ e:AXUIElement,_ p:String,_ d:Int){
  if d>40 {return}
  let role=str(e,kAXRoleAttribute)
  let t=str(e,kAXTitleAttribute), v=str(e,kAXValueAttribute), dv=str(e,kAXDescriptionAttribute)
  if !(t.isEmpty&&v.isEmpty&&dv.isEmpty&&role=="AXGroup"){ out.append("\(p)|\(role)|t=\(t)|v=\(v)|d=\(dv)") }
  for (i,k) in kids(e).enumerated(){ walk(k,"\(p)/\(i)",d+1) }
}
walk(w,"",0)
print(out.joined(separator:"\n"))
