import assert from 'node:assert/strict';
import test from 'node:test';
import {withBrowser} from './ui-browser.mjs';
// Run against Vite with Node's built-in test runner and an existing Chromium browser.
test('U01 isolates transport and selection while Convert is open', () => withBrowser(async ({js, call, until, wait})=>{
  const key=async(key,code=key,extra={})=>{
    await call('Input.dispatchKeyEvent',{type:'keyDown',key,code,...extra});
    await call('Input.dispatchKeyEvent',{type:'keyUp',key,code,...extra});
    await wait(40);
  };
  const click=async selector=>js(`document.querySelector(${JSON.stringify(selector)}).click()`);
  const selection=()=>js('document.querySelector("[data-testid=cue-row-c0]")?.className ?? ""');
  await click('[data-testid=cue-row-c0]');
  const before=await selection();
  await click('.mtop.tool');
  await click('[data-testid=tool-menu] button:nth-of-type(2)');
  await until('!!document.querySelector("[data-testid=convert-panel]")');
  assert.equal(await js('document.querySelector("dialog[open]").contains(document.activeElement)'),true);
  for(let i=0;i<24;i++) await key('Tab','Tab',{windowsVirtualKeyCode:9});
  assert.equal(await js('document.querySelector("dialog[open]").contains(document.activeElement)'),true);
  await js('document.querySelector("[data-testid=convert-panel]").focus()');
  await key(' ','Space');
  const playing=await js('document.querySelector(".tb2.play").classList.contains("on")');
  await key('Delete');
  const afterDelete=await selection();
  await key('Escape','Escape',{windowsVirtualKeyCode:27});
  const closed=await js('!document.querySelector("[data-testid=convert-panel]")');
  const afterEscape=await selection();
  assert.deepEqual({playing, afterDelete, afterEscape, closed}, {playing:false,afterDelete:before,afterEscape:before,closed:true});
}));
