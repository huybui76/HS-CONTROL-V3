import assert from 'node:assert/strict';
import test from 'node:test';
import { withBrowser } from './ui-browser.mjs';

function longCueFixture(laneCount = 1, duration = 18000) {
  const cue = {
    id:'long', name:'Hidden cue', mode:'trigger', osc_address:'/hidden', args:[],
    enabled:true, cue_enabled:true, duration_frames:duration, color:'#aa66ee', folder_id:'main',
  };
  const instance = {
    id:'long-block', cue_id:'long', folder_id:'main', track:'v1', start_frame:0,
    duration_frames:duration, mode:'trigger', enabled:true, hidden:true,
  };
  const project = {
    active_folder:'main', playing_song:'main', folders:[{
      id:'main', name:'Fixture', tracks:Array.from({length:laneCount}, (_, i) => ({
        id:'v'+(i+1), name:'V'+(i+1), kind:'video',
      })),
    }],
    instances:[instance], clips:[], cues:[cue],
  };
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = {unregisterListener() {}};
  window.__TAURI_INTERNALS__ = {
    metadata:{currentWindow:{label:'main'},currentWebview:{label:'main'}},
    transformCallback() { return 1; },
    async invoke(command) {
      switch (command) {
        case 'full_snapshot': return project;
        case 'cues': return {...project, revision:0};
        case 'transport': {
          const frame = window.perfStart == null ? window.perfFrame ?? Math.max(0, duration - 50)
            : 17950 + Math.floor((performance.now() - window.perfStart) * 30 / 1000);
          return {frame, timecode:String(frame), state:'playing', playing_song:'main',
            rate:'30', revision:0, epoch:1, transport_mode:'safe'};
        }
        case 'library':
        case 'ltc_devices':
        case 'audio_devices':
        case 'available_rates':
        case 'midi_ports': return [];
        case 'midi_learn_status': return null;
        case 'can_undo': return {undo:false,redo:false,depth:0};
        case 'resolume_map': return {clips:[]};
        default: return {};
      }
    },
  };
}

test('timeline scrollbar pans to the final cue at either vertical scroll position', () =>
  withBrowser(async ({js,call,until}) => {
    const bar = 'document.querySelector("[data-testid=timeline-scroll-x]")';
    const lanes = 'document.querySelector(".tl-scroll")';
    const frame = 'Number(document.querySelector(".tlhud").dataset.scroll)';
    await until(`!!${bar} && ${lanes}.scrollHeight > ${lanes}.clientHeight`);
    const bounds = await js(`${bar}.getBoundingClientRect().toJSON()`);
    const mouse = (type, x, buttons) => call('Input.dispatchMouseEvent', {
      type, x, y:bounds.top+bounds.height/2, button:'left', buttons, clickCount:1,
    });
    await mouse('mousePressed', bounds.left+12, 1);
    await mouse('mouseMoved', bounds.right-2, 1);
    await mouse('mouseReleased', bounds.right-2, 0);
    await until(`${frame} === Number(${bar}.max) && ${frame} > 17000`);
    assert.equal(await js(`${lanes}.scrollTop`), 0);

    await js(`${lanes}.scrollTop = ${lanes}.scrollHeight`);
    const bottom = await js(`${lanes}.scrollTop`);
    assert.ok(bottom > 0);
    assert.equal(await js(`${bar}.getBoundingClientRect().top`), bounds.top);
    await mouse('mousePressed', bounds.right-12, 1);
    await mouse('mouseMoved', bounds.left+2, 1);
    await mouse('mouseReleased', bounds.left+2, 0);
    await until(`${frame} === 0`);
    assert.equal(await js(`${lanes}.scrollTop`), bottom);

    await js(`document.querySelector('[data-testid=timeline-canvas]').dispatchEvent(
      new WheelEvent('wheel', {shiftKey:true, deltaY:400, cancelable:true})
    )`);
    await until(`${frame} === 100 && Number(${bar}.value) === ${frame}`);
  },1280,720,`(${longCueFixture})(16)`));

test('timeline hides its horizontal scrollbar when the whole song fits', () =>
  withBrowser(async ({js,until}) => {
    await until('document.querySelector(".tlhud")?.textContent.startsWith("1 lần · 1 cue")');
    assert.equal(await js('!!document.querySelector("[data-testid=timeline-scroll-x]")'), false);
  },1280,720,`(${longCueFixture})(1,45)`));

test('song list and timeline vertical scrollbars match the horizontal scrollbar palette', () =>
  withBrowser(async ({js,until}) => {
    await until('!!document.querySelector(".tl-scroll-x")');
    const colors = await js(`(() => {
      const track = getComputedStyle(document.querySelector('.tl-scroll-x')).backgroundColor;
      return ['.lc-body', '.tl-scroll'].map(selector => {
        const node = document.querySelector(selector);
        return {
          trackMatches: getComputedStyle(node, '::-webkit-scrollbar-track').backgroundColor === track,
          thumb: getComputedStyle(node, '::-webkit-scrollbar-thumb').backgroundColor,
        };
      });
    })()`);
    assert.deepEqual(colors, Array(2).fill({trackMatches:true, thumb:'rgb(88, 104, 129)'}));
  },1280,720,`(${longCueFixture})(16)`));

function withLongCue(task) {
  return withBrowser(async browser => {
    const {js,until} = browser;
    await until('document.querySelector(".tlhud")?.firstChild?.textContent.includes("1 lần · 1 cue")');
    await js(`(() => {
      const canvas = document.querySelector('[data-testid=timeline-canvas]');
      const rect = canvas.getBoundingClientRect();
      canvas.dispatchEvent(new WheelEvent('wheel',{
        ctrlKey:true,deltaY:-2400,clientX:rect.left+74,clientY:rect.top+35,cancelable:true,
      }));
    })()`);
    await until('Number(document.querySelector(".tlhud").dataset.zoom)===200');
    await js(`(() => {
      const canvas = document.querySelector('[data-testid=timeline-canvas]');
      const scroll = Number(document.querySelector('.tlhud').dataset.scroll);
      canvas.dispatchEvent(new WheelEvent('wheel',{
        shiftKey:true,deltaX:(17999.75-scroll)*200,cancelable:true,
      }));
    })()`);
    await until('Math.abs(Number(document.querySelector(".tlhud").dataset.scroll)-17999.75)<0.001');
    await task(browser);
  },1280,720,`(${longCueFixture})()`);
}

test('U04 measures draw duration and dropped frames', {skip: !process.env.HS_UI_PERF}, async () => {
  for (let run = 1; run <= 3; run++) {
    await withLongCue(async ({js}) => {
      const metrics = await js(`(async () => {
        const raf = () => new Promise(requestAnimationFrame);
        const percentile = (values,p) => {
          const sorted = [...values].sort((a,b)=>a-b);
          return sorted[Math.floor((sorted.length-1)*p)];
        };
        const calibration = [];
        let previous = await raf();
        for (let n=0;n<24;n++) {
          const current = await raf();
          calibration.push(current-previous);
          previous=current;
        }
        const interval = percentile(calibration,.5);
        const timeline = document.querySelector('.timeline');
        const clock = document.querySelector('[data-testid=tc-big]');
        const draws = [];
        const transport = [];
        const observer = new MutationObserver(records => {
          let draw = false;
          let frame = false;
          for (const record of records) {
            const node = record.target.nodeType===Node.TEXT_NODE ? record.target.parentElement : record.target;
            draw ||= !!node.closest?.('[data-testid=draw-ms]');
            frame ||= node===clock;
          }
          if (draw) draws.push(Number(timeline.querySelector('[data-testid=draw-ms]').textContent));
          if (frame) transport.push(Number(clock.textContent));
        });
        observer.observe(timeline,{subtree:true,characterData:true,childList:true});
        observer.observe(clock,{subtree:true,characterData:true,childList:true});
        const start = await raf();
        window.perfStart = performance.now();
        let last = start;
        let refreshDrops = 0;
        while (last - start < 3000) {
          const current = await raf();
          refreshDrops += Math.max(0,Math.round((current-last)/interval)-1);
          last = current;
        }
        observer.disconnect();
        const uniqueFrames = [...new Set(transport)];
        const transportDrops = uniqueFrames.at(-1) - uniqueFrames[0] + 1 - uniqueFrames.length;
        return {drawSamples:draws.length,drawMedian:percentile(draws,.50),drawP95:percentile(draws,.95),
          drawMax:Math.max(...draws),rafInterval:interval,refreshDrops,transportDrops,
          elapsedMs:Math.round(last-start),observedFrames:uniqueFrames.length,
          width:Number(document.querySelector('.tlhud').dataset.canvasW)};
      })()`);
      assert.ok(metrics.drawSamples > 0 && metrics.observedFrames > 0, JSON.stringify(metrics));
      console.log('U04 run', run, JSON.stringify(metrics));
    });
  }
});

test('U04 hidden cue hatching only draws strokes that can reach the viewport', () =>
  withLongCue(async ({js,until}) => {
    await js(`(() => {
      const ctx = document.querySelector('[data-testid=timeline-canvas]').getContext('2d');
      const original = ctx.stroke;
      window.strokeCount = 0;
      window.hatchCount = 0;
      ctx.stroke = function(...args) {
        window.strokeCount++;
        if (this.strokeStyle === 'rgba(255, 215, 102, 0.5)') window.hatchCount++;
        return original.apply(this,args);
      };
      window.perfFrame = 17951;
    })()`);
    await until('document.querySelector("[data-testid=tc-big]").textContent==="17951" && window.strokeCount>0');
    assert.ok(await js('window.hatchCount > 0'), 'The visible cue still has hatching');
    const count = await js('window.strokeCount');
    console.log('U04 total canvas strokes', count);
    assert.ok(count < 200,`Expected fewer than 200 canvas strokes for 50 visible pixels, saw ${count}`);
  }));
