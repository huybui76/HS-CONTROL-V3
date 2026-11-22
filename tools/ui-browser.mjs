import { spawn } from 'node:child_process';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as wait } from 'node:timers/promises';
export async function withBrowser(test, width=1280, height=720, bootstrap) {
  const profile=await mkdtemp(join(tmpdir(),'hs-ui-'));
  const browser=globalThis.process.env.HS_UI_BROWSER ?? '/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge';
  const process=spawn(browser,
    ['--headless=new','--no-first-run','--remote-debugging-port=0','--user-data-dir='+profile,'about:blank'], {stdio:'ignore'});
  let socket;
  try {
    let port;
    for(let i=0;i<150&&!port;i++){
      try { port=(await readFile(join(profile,'DevToolsActivePort'),'utf8')).split('\n')[0]; }
      catch { await wait(40); }
    }
    if(!port) throw Error('Edge DevTools did not start');
    const pages=await (await fetch('http://127.0.0.1:'+port+'/json/list')).json();
    socket=new WebSocket(pages.find(page=>page.type==='page').webSocketDebuggerUrl);
    await new Promise((ok,err)=>{socket.onopen=ok;socket.onerror=err;});
    let id=0;
    const pending=new Map();
    socket.onmessage=({data})=>{
      const message=JSON.parse(data);
      const resolver=pending.get(message.id);
      if (message.method==="Runtime.exceptionThrown" && globalThis.process.env.HS_UI_DEBUG) console.error(message.params.exceptionDetails.exception?.description ?? message.params.exceptionDetails.text);      if(resolver){ pending.delete(message.id); message.error ? resolver.reject(Error(message.error.message)) : resolver.resolve(message.result); }
    };
    const call=(method,params={})=>new Promise((resolve,reject)=>{
      const key=++id;pending.set(key,{resolve,reject});
      socket.send(JSON.stringify({id:key,method,params}));
    });
    const js=async(expression)=>{
      const result=await call('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});
      if(result.exceptionDetails) throw Error(result.exceptionDetails.exception?.description ?? result.exceptionDetails.text);
      return result.result.value;
    };
    const until=async(expression)=>{
      for(let i=0;i<100;i++){try{if(await js(expression))return;}catch{} await wait(40);}
      throw Error('not ready: '+expression);
    };
    await call('Emulation.setDeviceMetricsOverride',{width,height,deviceScaleFactor:1,mobile:false});
    await call('Page.enable');
    if (globalThis.process.env.HS_UI_DEBUG) await call('Runtime.enable');
    if (bootstrap) await call('Page.addScriptToEvaluateOnNewDocument',{source:bootstrap});
    await call('Page.navigate',{url:globalThis.process.env.HS_UI_URL ?? 'http://127.0.0.1:5193/'});
    await until('!!document.querySelector(".transport2")');
    await test({js,call,until,wait});
  } finally {
    socket?.close();
    const done=new Promise(resolve=>process.once('exit',resolve));
    if(process.exitCode===null){process.kill();await done;}
    await rm(profile,{recursive:true,force:true,maxRetries:4});
  }
}
