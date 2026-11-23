import { spawn } from 'node:child_process';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as wait } from 'node:timers/promises';
class DevToolsStartupError extends Error {}

function connectDebugger(socket) {
  return new Promise((resolve, reject) => {
    const fail = () => {
      clearTimeout(timer);
      reject(new DevToolsStartupError('Could not connect to browser DevTools'));
    };
    const timer = setTimeout(fail, 5000);
    socket.onopen = () => {
      clearTimeout(timer);
      resolve();
    };
    socket.onerror = fail;
  });
}

export async function withBrowser(test, width=1280, height=720, bootstrap) {
  try {
    await runBrowser(test, width, height, bootstrap);
  } catch (error) {
    // A fresh browser can stall its DevTools handshake. Only retry launch;
    // failures after the connection, including application assertions, surface.
    if (!(error instanceof DevToolsStartupError)) throw error;
    await runBrowser(test, width, height, bootstrap);
  }
}

async function runBrowser(test, width, height, bootstrap) {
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
    const pages=await (await fetch('http://127.0.0.1:'+port+'/json/list',{signal:AbortSignal.timeout(5000)})).json();
    socket=new WebSocket(pages.find(page=>page.type==='page').webSocketDebuggerUrl);
    await connectDebugger(socket);
    let id=0;
    const pending=new Map();
    socket.onmessage=({data})=>{
      const message=JSON.parse(data);
      const resolver=pending.get(message.id);
      if (message.method==="Runtime.exceptionThrown" && globalThis.process.env.HS_UI_DEBUG) {
        console.error(message.params.exceptionDetails.exception?.description ?? message.params.exceptionDetails.text);
      }
      if (resolver) {
        pending.delete(message.id);
        clearTimeout(resolver.timer);
        if (message.error) resolver.reject(Error(message.error.message));
        else resolver.resolve(message.result);
      }
    };
    socket.onclose=()=>{
      for (const {timer,reject} of pending.values()) {
        clearTimeout(timer);
        reject(Error('Browser DevTools disconnected'));
      }
      pending.clear();
    };
    const call=(method,params={})=>new Promise((resolve,reject)=>{
      if (socket.readyState !== WebSocket.OPEN) {
        reject(Error('Browser DevTools disconnected'));
        return;
      }
      const key=++id;
      const timer=setTimeout(()=>{
        pending.delete(key);
        reject(Error('Browser DevTools timed out: '+method));
      },20000);
      pending.set(key,{resolve,reject,timer});
      socket.send(JSON.stringify({id:key,method,params}));
    });
    const js=async(expression)=>{
      const result=await call('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});
      if(result.exceptionDetails) throw Error(result.exceptionDetails.exception?.description ?? result.exceptionDetails.text);
      return result.result.value;
    };
    const until=async(expression)=>{
      for(let i=0;i<100;i++){
        try {
          if(await js(expression)) return;
        } catch (error) {
          if (error.message.startsWith('Browser DevTools')) throw error;
        }
        await wait(40);
      }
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
    if(process.exitCode===null && process.signalCode===null){
      process.kill('SIGKILL');
      await done;
    }
    await rm(profile,{recursive:true,force:true,maxRetries:4});
  }
}
