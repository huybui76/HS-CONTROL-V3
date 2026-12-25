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

function convertMock(finishBeforeReply, scenario) {
  const audio = scenario === 'audio';
  const ltcToolbar = scenario === 'ltc-toolbar' || scenario === 'ltc-setup';
  const ltcCalls = window.ltcCalls = [];
  window.ltcSignal = false;
  window.ltcSamples = [];
  window.ltcManualPlays = 0;
  let ltcRunning = false;
  let ltcDevice = scenario === 'ltc-toolbar' ? 'Stage LTC' : '';

  const songStatus = scenario === 'song-status';
  const followSync = scenario === 'audio-follow-sync';
  const audioFollow = scenario === 'audio-follow' || followSync;
  const followClip = { id: 'reference', folder_id: 'main', media_id: 'music', name: 'Nhạc thử', track: 'a1', start_frame: 0, duration_frames: 2400, source_in_secs: 0 };
  const followModes = [null, null];
  const followRequests = window.followRequests = [];
  const followSyncRequests = window.followSyncRequests = [];
  const followRangeRequests = window.followRangeRequests = [];
  const endMusicRequests = window.endMusicRequests = [];
  let endMusic = false;
  let autoNext = false;
  let followEpoch = 42;
  let followRange = 10;
  if (followSync) window.setMicReading = (offset_ms, synchronized) => {
    followModes[1] = { phase:'locked', last_match: {
      position_seconds:12.42, offset_ms, epoch:followEpoch, range_seconds:followRange, synchronized,
    } };
  };
  if (audioFollow) window.loseMicMatch = () => {
    followModes[1] = { phase: 'uncertain', last_match: followModes[1].last_match };
  };
  let viewedSong = 'b';
  let songState = 'playing';
  let playingSong = 'a';
  let songFrame = 25;
  let songRevision = 0;
  const songOffsetEdits = window.songOffsetEdits = [];
  let songTimecode = '00:00:00:25';
  if (songStatus) window.setSongFrame = (frame, timecode) => { songFrame = frame; songTimecode = timecode; };
  const songFolders = [
    { id: 'a', name: 'Mở Màn', color: '#bd95fa', tracks: [], children: ['intro'] },
    { id: 'b', name: 'Tiết Mục Chính Với Tên Dài', color: '#75d6c0', tracks: [], children: ['lights'] },
  ];
  if (songStatus) localStorage.setItem('hs.sidebarWidth', JSON.stringify({ left: 170 }));
  const pasteSingle = scenario === 'paste-single';
  const documentExport = scenario === 'document';
  const staleOgg = scenario === 'stale-ogg';
  const saveAs = scenario === 'save-as';
  const anchorAudit = scenario === 'anchor-audit';
  const quitUntitled = scenario === 'quit-untitled';
  const quitDirty = scenario === 'quit-dirty' || quitUntitled;
  const startupRecovery = scenario === 'startup-recovery';
  const quitOrder = window.quitOrder = [];
  let finishDocument;
  window.finishDocument = () => finishDocument?.();
  const smpte = scenario === 'smpte';
  const rapidPresses = scenario === 'rapid-presses';
  const envelopeDirect = scenario === 'envelope-direct';
  const contextEdit = scenario === 'context-edit';
  const oscArgs = scenario === 'osc-args';
  const oscFloat = scenario === 'osc-float';
  const envelope = scenario === 'osc-labels' || scenario === 'envelope' || envelopeDirect || smpte || rapidPresses || contextEdit || oscArgs || oscFloat;
  const cues = envelope ? [{id:'float-cue',name:'Fader',mode:'float',osc_address:'/fader',args:[],enabled:true,duration_frames:30,color:'#aa66ee',folder_id:'main'}] : [];
  if (songStatus) cues.push(
    {id:'intro',name:'Intro sân khấu',mode:'trigger',osc_address:'/intro',args:[],enabled:true,duration_frames:1,folder_id:'a'},
    {id:'lights',name:'Ánh sáng sân khấu',mode:'trigger',osc_address:'/lights',args:[],enabled:true,duration_frames:1,folder_id:'b'},
  );
  const instances = envelope ? [{id:'env-block',cue_id:'float-cue',folder_id:'main',track:'v1',start_frame:10,duration_frames:30,mode:'float',enabled:true,envelope:[{at:0,value_milli:100},{at:20,value_milli:600}]}] : [];
  const contextCalls = window.contextCalls = [];
  let contextClipboard = 0;
  const videoLanes = contextEdit ? ['v4', 'v2'] : ['v1'];
  if (contextEdit) {
    instances[0].track = 'v2';
    instances.push({ ...instances[0], id:'other-block', start_frame:56 });
  }
  if (scenario === 'osc-labels') {
    Object.assign(cues[0],{name:'Layer 2 · Opacity',osc_address:'/composition/layers/2/video/opacity'});
    instances[0].duration_frames = 45;
    for (const n of [1,2]) {
      const id = 'clip'+n;
      cues.push({...cues[0],id,name:'Layer 12 · Clip '+n,mode:'trigger',osc_address:'/composition/layers/12/clips/'+n+'/connect'});
      instances.push({...instances[0],id,cue_id:id,mode:'trigger',start_frame:48+n*16,duration_frames:10,envelope:[]});
    }
    window.painted=[];
    const paint=CanvasRenderingContext2D.prototype.fillText;
    CanvasRenderingContext2D.prototype.fillText=function(text,...args){
      if(window.painted.length<5000) window.painted.push([text,this.fillStyle]);
      return paint.call(this,text,...args);
    };
  }
  if (envelopeDirect) instances[0].envelope.push({at:29,value_milli:820});
  if (rapidPresses) {
    instances[0].mode = 'trigger';
    instances[0].duration_frames = 1;
    instances[0].recorded = true;
    instances.push({...instances[0], id:'second-press', start_frame:11, duration_frames:30});
    window.pressFrames = instances.map(instance => instance.start_frame);
  }
  const envelopeCommits = window.envelopeCommits = [];
  const smpteCommits = window.smpteCommits = [];
  if (oscArgs) instances[0].args = [{type:'int',value:2}];
  if (oscFloat) instances[0].args = [{type:'float',value:Math.fround(0.37)}];
  const oscArgWrites = window.oscArgWrites = [];
  const files = ['one', 'two'].map(id => ({
    id, path: '/fixtures/' + id + '.mp3', relative_path: '', format:'mp3',
    duration_sec: 1, sample_rate: 48000, channels:2, bit_depth:null, size_bytes:6000, error:null,
  }));
  let batch = null;
  let next = 1;
  const calls = window.convertCalls = [];
  const handlers = new Map();
  const listeners = new Map();
  const send = (event,payload) => {
    for (const entry of listeners.values()) {
      if(entry.event===event) handlers.get(entry.handler)?.({ event, payload });
    }
  };
  window.sendNativeDrag = (type, payload = {}) => send(`tauri://drag-${type}`, payload);
  window.requestNativeQuit = () => send(quitDirty ? 'close-requested-dirty' : 'document-batch-quit-requested', null);
  localStorage.setItem('hs.convert.settings',JSON.stringify({out_dir:'/fixtures/output',format:staleOgg?'ogg':'wav'}));
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener(_, id) { listeners.delete(id); } };
  window.__TAURI_INTERNALS__ = {
    metadata:{currentWindow:{label:'main'},currentWebview:{label:'main'}},
    transformCallback(cb){ const id=next++; handlers.set(id,cb); return id; },
    async invoke(command,args={}){
      if (command.startsWith('convert_')) calls.push(command);
      switch(command){
        case 'audio_follow_inputs': return { microphone:'MacBook Microphone', aux:[{name:'USB AUX',channels:2}] };
        case 'audio_follow_start': {
          const request = args.request;
          followRequests.push(request);
          followRange = request.rangeSeconds ?? 10;
          const aux = request.source === 'aux';
          const reading = { position_seconds:12.42, offset_ms:aux ? -2300 : 1750,
            epoch:followEpoch, range_seconds:followRange, synchronized:false };
          const status = { phase:'locked', last_match: reading };
          followModes[aux ? 0 : 1] = status;
          return status;
        }
        case 'audio_follow_stop': followModes[args.source === 'aux' ? 0 : 1] = null; return;
        case 'audio_follow_status': return followModes;
        case 'audio_follow_apply':
          followSyncRequests.push([command,args.source,args.epoch,args.offsetMs]);
          followEpoch += 1;
          return true;
        case 'audio_follow_set_auto':
          followSyncRequests.push([command,args.enabled]);
          return;
        case 'audio_follow_set_range':
          followRangeRequests.push(args.seconds);
          followRange = args.seconds;
          return;
        case 'set_auto_next': autoNext = args.enabled; return;
        case 'set_end_music':
          endMusicRequests.push(args.enabled);
          endMusic = args.enabled;
          if (!endMusic) autoNext = false;
          return;
        case 'main_set_pinned': (window.mainPinCalls ??= []).push(args.pinned); return;
        case 'plugin:event|listen': { const id=next++; listeners.set(id,args); return id; }
        case 'plugin:dialog|open': if (anchorAudit) return '/fixtures/anchored.showproj';
          return args.options.directory ? '/fixtures/result' : ['/fixtures/one.pdf'];
        case 'load_project': return [{
          cue_id:'cue', song:'Bài thử', lanes:['V1'], name:'Cue thử', smpte:'00:00:12;04',
          mode:'trigger', address:'/clip', outputs:['A (127.0.0.1:7000)'], active:true,
        }];
        case 'plugin:dialog|save':
          if (quitUntitled && window.cancelQuitSave) return null;
          return '/fixtures/copy.showproj';
        case 'save_project':
          if (!saveAs) return;
          return new Promise((resolve, reject) => {
            window.saveRequest = args.requestId;
            window.rejectSave = reject;
            send('save-as-progress', {request_id:args.requestId,
              files_done:1,files_total:2,bytes_done:12000,bytes_total:20000});
          });
        case 'cancel_save_as':
          window.cancelledSave = args.requestId;
          window.rejectSave('Đã hủy Save As');
          return;
        case 'document_open': return {id:1,pages:[{width:1280,height:720}]};
        case 'document_preview': return {size:{width:1280,height:720},url:''};
        case 'document_export':
          quitOrder.push('stage');
          return new Promise(resolve => {
            finishDocument = () => {
              quitOrder.push('cleanup');
              resolve({count:1,directory:'/fixtures/result',errors:[],cancelled:false});
            };
          });
        case 'document_cancel_export':
          quitOrder.push('cancel');
          return;
        case 'save_and_quit':
          window.savedQuitPath = args.path ?? null;
          quitOrder.push('quit');
          return;
        case 'ffmpeg_status': return { ok:true, formats:staleOgg?['ogg','wav']:['wav'] };
        case 'convert_files': return files;
        case 'convert_snapshot': return batch ? structuredClone(batch) : null;
        case 'convert_start': {
          batch={run_id:1,running:true,paused:false,jobs:files,progress:{},done:0,total:2,finished:null};
          if(finishBeforeReply){
            const finished={run_id:1,done:2,error:0,skipped:0,cancelled:0,out_dir:'/fixtures/output'};
            Object.assign(batch,{running:false,finished,done:2});
            send('convert://finished',finished);
            await new Promise(resolve=>setTimeout(resolve,120));
          }
          return 2;
        }
        case 'convert_pause': batch.paused=true; return;
        case 'convert_resume': batch.paused=false; return;
        case 'convert_cancel': {
          const finished={run_id:1,done:0,error:0,skipped:0,cancelled:2,out_dir:'/fixtures/output'};
          Object.assign(batch,{running:false,paused:false,finished,done:2});
          send('convert://finished',finished);
          return;
        }
        case 'set_folder_switch':
          songFolders.find(song=>song.id===args.id)[args.field]=args.value;
          songRevision++;
          return;
        case 'set_folder_color':
          songFolders.find((song) => song.id === args.id).color = args.color;
          songRevision++;
          return;
        case 'set_folder_offset': {
          const fields = args.timecode.split(':').map(Number);
          const offset_frames = ((fields[0] * 60 + fields[1]) * 60 + fields[2]) * 30 + fields[3];
          songFolders.find((song) => song.id === args.id).offset_frames = offset_frames;
          songOffsetEdits.push(args);
          songRevision++;
          return;
        }
        case 'select_folder': if (songStatus) viewedSong = args.id; return;
        case 'transport_play': if (ltcToolbar) window.ltcManualPlays++; if (songStatus) { playingSong = viewedSong; songState = 'playing'; } return;
        case 'transport_pause': if (songStatus) songState = 'paused'; return;
        case 'transport_stop': if (songStatus) songState = 'stopped'; return;
        case 'transport_nudge': (window.nudges ??= []).push(args.seconds); return;
        case 'add_lane': window.addedLaneKind = args.kind; return 'r1';
        case "full_snapshot": return songStatus
          ? {active_folder:viewedSong,playing_song:playingSong,folders:songFolders,instances:[],clips:[],cues}
          : audio
          ? {active_folder:"b",playing_song:"a",folders:[{id:"a",name:"A",tracks:[]},{id:"b",name:"B",tracks:[]}],instances:[],clips:[],cues:[]}
          : {active_folder:"main",folders:[{id:"main",name:"Fixture",tracks:envelope ? videoLanes.map(id=>({id,name:id.toUpperCase(),kind:"video"})) : []}],instances,clips:audioFollow ? [followClip] : [],cues};
        case 'dedupe_cues': window.pressFrames.pop(); return 1;
        case 'clips_copy':
        case 'clips_cut': contextCalls.push([command, args]); return ++contextClipboard;
        case 'clipboard_size': return contextClipboard;
        case 'clips_duplicate': contextCalls.push([command, args]); return [];
        case 'clips_delete': contextCalls.push([command, args]); return;
        case 'clips_paste':
          window.pasteFrame = args.frame;
          if (contextEdit) contextCalls.push([command, args]);
          if (contextEdit && window.lockContextLane) throw 'Làn V4 đang khóa.';
          return [];
        case 'transport': return songStatus
          ? {frame:songFrame,timecode:songTimecode,state:songState,rate:'30',revision:songRevision,active_folder:viewedSong,playing_song:playingSong,playhead:0}
          : audio
          ? {frame:900,state:'playing',rate:'30',revision:0,active_folder:'b',playing_song:'a',playhead:87}
          : pasteSingle ? {frame:135,state:'playing',rate:'30',revision:0,active_folder:'main',playing_song:'main',playhead:41}
          : followSync ? {frame:300,state:'playing',epoch:followEpoch,rate:'30',active_folder:'main',playing_song:'main',timecode:'00:00:10:00',revision:0}
          : {frame:0,state:'stopped',rate:smpte ? '29.97' : '30',timecode:smpte ? '00:00:00;00' : '00:00:00:00',revision:0,end_music:endMusic,auto_next:autoNext,transport_mode:window.testMode ?? 'safe',chase_enabled:!!window.testChase,advance_count:window.advanceCount ?? 0};
        case 'cues': if (songStatus) return {revision:songRevision,cues,instances:[],clips:[],folders:songFolders,active_folder:viewedSong,playing_song:playingSong};
          return {revision:envelopeCommits.length+smpteCommits.length+oscArgWrites.length,cues,instances:structuredClone(instances),clips:audioFollow ? [followClip] : []};
        case 'set_instance_field':
          if (oscArgs && args.field === 'args') {
            oscArgWrites.push(args.id);
            instances[0].args = args.value;
          }
          if (oscFloat && args.field === 'args') {
            oscArgWrites.push(args.value[0].value);
            instances[0].args = [{type:'float',value:Math.fround(args.value[0].value)}];
          }
          if (args.field === 'smpte_frame') {
            smpteCommits.push(args.value);
            cues[0].smpte_frame = args.value;
          }
          if (args.field === 'envelope') {
            envelopeCommits.push(args.value);
            instances[0].envelope = args.value;
          }
          return;
        case 'project_status': return {package:(documentExport || saveAs || (quitDirty && !quitUntitled)) ? '/fixtures/fixture.showproj' : null,dirty:quitDirty,name:'Fixture',revision:'0'};
        case 'recovery_available':
          if (songStatus) {
            window.recoveryChecks = (window.recoveryChecks ?? 0) + 1;
            if (window.holdRecoveryCheck) {
              return new Promise(resolve => { window.finishRecoveryCheck = resolve; });
            }
          }
          return startupRecovery;
        case 'recover_from_autosave': window.recoveryInvoked = true; return;
        case "can_undo": return {undo:false,redo:false,depth:0};
        case 'available_rates': return [];
        case "resolume_map": return {clips:[]};
        case "audio_devices": return [];
        case 'ltc_config': return {device:ltcDevice, chase:false};
        case 'ltc_devices': return ltcToolbar
          ? ['Stage LTC','Backup'].map(name => ({name, channels:2, sample_rate:48000})) : [];
        case 'ltc_status': return {running:ltcRunning, chase:ltcRunning, live:ltcRunning && window.ltcSignal,
          device:ltcDevice, frames:0, rejected:0,
          peak:ltcRunning ? Math.max(0, ...window.ltcSamples.map(Math.abs)) : 0,
          waveform:ltcRunning ? window.ltcSamples : [], chase_state:'Idle'};
        case 'ltc_start': ltcCalls.push(['start',args]); ltcRunning = true; return {device:args.device};
        case 'ltc_stop': ltcCalls.push(['stop']); ltcRunning = false; return;
        case 'ltc_set_device': ltcCalls.push(['device',args]); ltcDevice = args.device; return;
        case "midi_learn_status": return null;
        case "midi_ports": return [];
        case 'library': return audio ? [{id:'media',name:'fixture.wav',sample_rate:48000,duration_secs:1}] : [];
        case 'place_audio':
          window.audioPlacement = { ...args, song: 'b' };
          return 'clip';
        default: return {};
      }
    },
  };
}

const click = ({js}, selector) => js(`document.querySelector(${JSON.stringify(selector)}).click()`);
async function openConvert(browser) {
  await click(browser,'.mtop.tool');
  await click(browser,'[data-testid=tool-menu] button:nth-of-type(2)');
  await browser.until('!!document.querySelector("[data-testid=convert-panel]")');
}
const enabled = id => `!document.querySelector('[data-testid=${id}]').disabled`;
const paused = 'document.querySelector("[data-testid=cv-pause]").title==="Tiếp tục"';

test('Music imports all paths dropped on its Finder target in the Retina webview', () =>
  withBrowser(async browser => {
    const {js,until,call} = browser;
    await call('Emulation.setDeviceMetricsOverride', {width:900,height:650,deviceScaleFactor:2,mobile:false});
    await click(browser, '[data-testid="tab-nhac"]');
    const paths = ['/fixtures/Nhạc thử.wav', '/fixtures/Thử nhiều file.mp3'];
    const drop = outside => js(`(() => {
      const box = document.querySelector('[data-testid="import-media"]').getBoundingClientRect();
      window.sendNativeDrag('drop', {
        position:{x:Math.floor(${outside ? 'box.right + 100' : 'box.left + box.width / 2'}),y:Math.floor(box.top + box.height / 2)},
        paths:${JSON.stringify(paths)},
      });
    })()`);
    await drop(true);
    assert.deepEqual(await js('window.musicDropImports'), []);
    await drop(false);
    await until('document.querySelector("[data-testid=media-msg]")?.textContent.includes("Đã nhập 2/2 file")');
    assert.deepEqual(await js('window.musicDropImports'), paths);
    const names = () => js('Array.from(document.querySelectorAll("[data-testid=media-item] .lc-sname"), el => el.textContent)');
    assert.deepEqual(await names(), ['Thử nhiều file.mp3', 'Nhạc thử.wav']);
    await click(browser, '[data-testid="media-sort"]');
    assert.deepEqual(await names(), ['Nhạc thử.wav', 'Thử nhiều file.mp3']);
    await click(browser, '[data-testid="tab-bai"]');
    await click(browser, '[data-testid="tab-nhac"]');
    await until('document.querySelectorAll("[data-testid=media-item]").length === 2');
    assert.deepEqual(await names(), ['Thử nhiều file.mp3', 'Nhạc thử.wav']);
    await click(browser, '[data-testid="tab-bai"]');
    await js(`window.sendNativeDrag('drop',{position:{x:40,y:120},paths:${JSON.stringify(paths)}})`);
    assert.deepEqual(await js('window.musicDropImports'), paths);
  }, 900,650,`(${convertMock})(false); (${function () {
    Object.defineProperty(navigator, 'platform', { value: 'MacIntel' });
    const invoke = window.__TAURI_INTERNALS__.invoke;
    const items = [];
    window.musicDropImports = [];
    window.__TAURI_INTERNALS__.invoke = async (command, args) => {
      if (command === 'library') return structuredClone(items);
      if (command === 'import_media') {
        window.musicDropImports.push(args.path);
        const item = {id:args.path,name:args.path.split('/').at(-1),sample_rate:48000,duration_secs:1};
        items.push(item);
        return item;
      }
      return invoke(command, args);
    };
  }})();`));

async function songMenu(browser,id) {
  await browser.js(`document.querySelector('[data-testid="folder-name-${id}"]').dispatchEvent(
    new MouseEvent('contextmenu',{bubbles:true,cancelable:true,clientX:130,clientY:310}))`);
  await browser.until('!!document.querySelector("[data-testid=song-menu]")');
}

test('music preview resets output errors and music removal preserves timecode', () =>
  withBrowser(async browser => {
    const {js,until} = browser;
    const row = name => `document.querySelector('[data-testid="preview-${name}"]').closest('li')`;
    const dialogHasInset = `(() => {
      const panel = document.querySelector('.media-remove-dialog');
      const box = panel.getBoundingClientRect();
      const heading = panel.querySelector('h3').getBoundingClientRect();
      const close = panel.querySelector('[data-modal-focus]').getBoundingClientRect();
      return heading.left - box.left >= 16 && heading.top - box.top >= 14
        && close.left - box.left >= 16 && box.bottom - close.bottom >= 14
        && panel.scrollWidth === panel.clientWidth;
    })()`;
    const pick = (selector, value) => js(`(() => {
      const select = document.querySelector(${JSON.stringify(selector)});
      select.value = ${JSON.stringify(value)};
      select.dispatchEvent(new Event('change', {bubbles:true}));
    })()`);
    await click(browser, '[data-testid="tab-nhac"]');
    await until('Array.from(document.querySelectorAll("[data-testid=audio-device] option")).some(option => option.value === "Enco Buds")');
    await pick('[data-testid="audio-device"]', 'Enco Buds');
    await until('window.musicOutput === "Enco Buds"');
    await click(browser, '[data-testid="preview-Madelynn.wav"]');
    await until('document.querySelector("[data-testid=preview-error]")?.textContent.includes("Enco Buds")');
    await pick('[data-testid="audio-device"]', 'MacBook Pro Speakers');
    await until('window.musicOutput === "MacBook Pro Speakers" && !document.querySelector("[data-testid=preview-error]")');
    assert.equal(await js('document.querySelector("[data-testid=media-audio-device]").value'), 'MacBook Pro Speakers');
    await click(browser, '[data-testid="preview-Madelynn.wav"]');
    await until(`${row('Madelynn.wav')}.textContent.includes("Đang nghe thử")`);
    await click(browser, '[data-testid="preview-Baira.wav"]');
    await until(`${row('Baira.wav')}.textContent.includes("Đang nghe thử") && !${row('Madelynn.wav')}.textContent.includes("Đang nghe thử")`);
    await js('window.musicPreview = null');
    await until(`!${row('Baira.wav')}.textContent.includes("Đang nghe thử")`);
    await click(browser, '[data-testid="remove-Baira.wav"]');
    await until('!!document.querySelector("dialog[open] [data-testid=media-remove-confirm]")');
    assert.match(await js('document.querySelector("dialog[open]").textContent'), /File gốc.*giữ/);
    assert.ok(await js(dialogHasInset));
    assert.deepEqual(await js('window.musicRemovals'), []);
    await click(browser, '[data-testid="media-remove-confirm"]');
    await until('!document.querySelector(\'[data-testid="preview-Baira.wav"]\')');
    assert.deepEqual(await js('window.musicRemovals'), ['baira']);
    await click(browser, '[data-testid="remove-Zoshy-Nguoi-Toi-Yeu-beatback-master-fix-extended-stage-mix.wav"]');
    await until('document.querySelector("dialog[open]")?.textContent.includes("timeline")');
    assert.match(await js('document.querySelector("dialog[open]").textContent'), /Giữ nguyên bài timecode/);
    assert.ok(await js(dialogHasInset));
    await click(browser, '[data-testid="media-remove-confirm"]');
    await until('window.musicRemovals.length === 2');
    assert.deepEqual(await js('window.removalClips'), ['audio']);
    await click(browser, '[data-testid="tab-bai"]');
    await songMenu(browser,"main");
    await click(browser, '[data-testid="folder-del-main"]');
    await until('!!document.querySelector("[data-testid=song-remove-music]")');
    await click(browser, '[data-testid="song-remove-music"]');
    await until('!!window.removedAudio');
    assert.deepEqual(await js('window.removedAudio'), {ids:['audio'], audioOnly:true});
  }, 900,650,`(${convertMock})(false); (${function () {
    const invoke = window.__TAURI_INTERNALS__.invoke;
    const items = [
      {id:'baira',name:'Baira.wav',sample_rate:48000,duration_secs:95},
      {id:'madelynn',name:'Madelynn.wav',sample_rate:48000,duration_secs:80},
      {id:'missing',name:'Thiếu file.wav',sample_rate:48000,duration_secs:20,missing:true},
      {id:'zoshy',name:'Zoshy-Nguoi-Toi-Yeu-beatback-master-fix-extended-stage-mix.wav',sample_rate:48000,duration_secs:90},
    ];
    window.musicOutput = '';
    window.musicPreview = null;
    window.musicRemovals = [];
    window.__TAURI_INTERNALS__.invoke = async (command, args) => {
      if (command === 'audio_devices') return ['Enco Buds', 'MacBook Pro Speakers'];
      if (command === 'audio_set_device') {
        window.musicOutput = args.device;
        window.musicPreview = null;
        return;
      }
      if (command === 'preview_play') {
        if (window.musicOutput === 'Enco Buds') throw new Error('Không thấy thiết bị “Enco Buds”');
        window.musicPreview = args.mediaId;
        return;
      }
      if (command === 'preview_stop') { window.musicPreview = null; return; }
      if (command === 'audio_level') return {peak:0, device:window.musicOutput, preview_media_id:window.musicPreview};
      if (command === 'library') return structuredClone(items);
      if (command === 'clips_delete') { window.removedAudio = args; return; }
      if (command === 'remove_media') {
        window.removalClips = args.clipIds;
        window.musicRemovals.push(args.mediaId);
        items.splice(items.findIndex(item => item.id === args.mediaId), 1);
        return;
      }
      const result = await invoke(command, args);
      if (command === 'cues' || command === 'full_snapshot') result.clips = [{
        id:'audio', folder_id:'main', media_id:'zoshy', track:'a1', start_frame:0, duration_frames:90,
        source_in_secs:0, name:'Zoshy.wav',
      }];
      return result;
    };
  }})();`));

test('F06 restores a paused two-file batch and enables Resume and Cancel', () =>
  withBrowser(async browser => {
    const {js,until,call}=browser;
    await openConvert(browser);
    await until(enabled('cv-convert'));
    await click(browser,'[data-testid=cv-convert]');
    await until(enabled('cv-pause'));
    await click(browser,'[data-testid=cv-pause]');
    await until(paused);
    await call('Input.dispatchKeyEvent',{type:'keyDown',key:'Escape',code:'Escape',windowsVirtualKeyCode:27});
    await call('Input.dispatchKeyEvent',{type:'keyUp',key:'Escape',code:'Escape',windowsVirtualKeyCode:27});
    await until('!!document.querySelector("[data-testid=cv-close-choice]")');
    await click(browser,'[data-testid=cv-close-choice] button:nth-of-type(2)');
    await until('!document.querySelector("[data-testid=convert-panel]")');
    await openConvert(browser);
    await until('document.querySelector("[data-testid=cv-count]").textContent==="2"');
    await browser.wait(200);
    assert.equal(await js(enabled('cv-pause')+' && '+enabled('cv-cancel')+' && '+paused),true);
    await click(browser,'[data-testid=cv-pause]');
    await until('window.convertCalls.includes("convert_resume")');
    await click(browser,'[data-testid=cv-cancel]');
    await until('window.convertCalls.includes("convert_cancel")');
    await until('!('+enabled('cv-cancel')+')');
  },1280,720,`(${convertMock})(false)`));

test('F06 keeps a batch finished even when the start reply arrives later', () =>
  withBrowser(async browser => {
    const {js,until}=browser;
    await openConvert(browser);
    await until(enabled('cv-convert'));
    await click(browser,'[data-testid=cv-convert]');
    await until('window.convertCalls.includes("convert_start")');
    await browser.wait(500);
    assert.equal(await js(enabled('cv-convert')+' && !('+enabled('cv-pause')+')'),true);
  },1280,720,`(${convertMock})(true)`));

test('F04 adds audio at the viewed song playhead while another song plays', () =>
  withBrowser(async browser => {
    const {js,until}=browser;
    await until('document.querySelector("[data-testid=who]").textContent.includes("Đang phát: A")');
    await js('Array.from(document.querySelectorAll("button.mtop")).find(e=>e.textContent==="Xem").click()');
    await click(browser,'[data-testid=view-menu] button:nth-of-type(2)');
    await until(`!!document.querySelector('[data-testid="place-fixture.wav"]')`);
    await click(browser,'[data-testid="place-fixture.wav"]');
    await until('!!window.audioPlacement');
    assert.deepEqual(await js('window.audioPlacement'), {mediaId:'media', track:'a1', startFrame:87, song:'b'});
  },1280,720,`(${convertMock})(false,"audio")`));

test('responsive clocks keep both timecodes visible while switching labels between rows and columns', () =>
  withBrowser(async ({js,until}) => {
    await until(`!!document.querySelector('[data-testid="folder-playing-a"]') && !!document.querySelector('[data-testid="folder-viewing-b"]')`);
    for (const width of [646, 864, 920, 1000, 1066, 1440, 863, 585, 584, 466, 326, 646]) {
      const clocks = await js(`(() => {
        const row = document.querySelector('.readouts');
        row.style.width = '${width}px';
        return [...row.children].map(card => {
          const val = card.querySelector('.val');
          const caption = card.querySelector('.lbl,.name');
          const label = caption.getBoundingClientRect();
          const v = val.getBoundingClientRect(), box = card.getBoundingClientRect();
          return {text:caption.innerText.trim(),inset:label.left-box.left-card.clientLeft,gap:v.left-label.right,
            labelSize:getComputedStyle(caption).fontSize,weight:getComputedStyle(caption).fontWeight,
            size:parseFloat(getComputedStyle(val).fontSize), above:label.bottom <= v.top + 0.1,
            left:label.right < v.left, fits:label.left >= box.left && v.left >= box.left && v.right <= box.right
              && v.bottom <= box.bottom && val.scrollWidth <= val.clientWidth + 1};
        });
      })()`);
      assert.equal(clocks[0].text,'NOW');
      assert.equal(clocks[2].text,'LEFT');
      for (const clock of clocks) assert.ok(clock.fits, JSON.stringify({width,clocks}));
      for (const clock of [clocks[0],clocks[2]]) {
        if (width >= 864) {
          assert.equal(clock.inset,12);
          assert.ok(clock.gap >= 12,JSON.stringify({width,clock}));
        }
        assert.equal(clock.labelSize,'9.6px');
        assert.equal(clock.weight,'800');
        if (width >= 585) assert.equal(clock.size,width >= 864 ? 36.4 : 24);
        assert.ok(width >= 864 ? clock.left : clock.above,JSON.stringify({width,clocks}));
      }
      if (width >= 585) assert.equal(clocks[1].size,20);
    }
  }, 1500, 760, `(${convertMock})(false,"song-status")`));

test('song sidebar distinguishes viewing, live playback and pause at minimum width', () =>
  withBrowser(async browser => {
    const {js,until}=browser;
    const card = id => `document.querySelector('[data-testid="folder-${id}"]')`;
    const label = (kind,id) => `document.querySelector('[data-testid="folder-${kind}-${id}"]')`;
    const appearance = id => js(`(() => {
      const card = ${card(id)};
      const css = getComputedStyle(card);
      return [css.animationName,css.backgroundColor,css.getPropertyValue('--song-color').trim(),
        css.outlineWidth,css.outlineColor];
    })()`);
    await until(`!!${card('a')} && !!${card('b')} && document.querySelector('.tb2.play').classList.contains('on')`);
    assert.match(await js(`${card('a')}.textContent`), /Đang phát/);
    assert.match(await js(`${card('b')}.textContent`), /Đang xem/);
    const [,purple] = await appearance('a');
    const [,teal] = await appearance('b');
    assert.notEqual(purple,teal);
    assert.deepEqual((await appearance('a')).slice(0,4), ['song-playing-pulse',purple,'#bd95fa','4px']);
    assert.deepEqual(await appearance('b'), ['none',teal,'#75d6c0','4px','rgb(255, 177, 62)']);
    const phases = await js(`(() => {
      const card = ${card('a')};
      const pulse = card.getAnimations()[0];
      const phases = [0,1000,2000].map(time => {
        pulse.currentTime = time;
        const css = getComputedStyle(card);
        return [css.outlineColor,css.opacity,css.backgroundColor,card.offsetWidth,card.offsetHeight];
      });
      return [pulse.effect.getTiming().duration, ...phases];
    })()`);
    assert.equal(phases[0],2000);
    assert.equal(phases[1][0],'rgb(71, 241, 140)');
    assert.equal(phases[2][0],'rgba(71, 241, 140, 0.52)');
    assert.deepEqual(phases[1].slice(1),phases[2].slice(1));
    assert.deepEqual(phases[1],phases[3]);
    assert.equal(await js(`document.querySelectorAll('.lc-song-swatch,.lc-olbl').length`),0);
    assert.equal(await js(`[...document.querySelectorAll('.lc-folder')].every(card => {
      const items = [...card.querySelectorAll('.lc-oval,.lc-pill,.lc-ico')];
      const input = items[0];
      return items.length === 3 && input.scrollWidth <= input.clientWidth + 1
        && input.getBoundingClientRect().top >= card.querySelector('.lc-fname').getBoundingClientRect().bottom
        && items.every((item,i) => !i || item.getBoundingClientRect().left >= items[i-1].getBoundingClientRect().right);
    })`),true);
    assert.equal(await js(`document.querySelectorAll('[data-testid^="folder-color-"],[data-testid^="folder-del-"]').length`),0);
    assert.equal(await js(`(()=>{const t=${card('b')}.querySelector('.lc-fname');
      return Math.round(t.getBoundingClientRect().height / parseFloat(getComputedStyle(t).lineHeight));})()`),2);
    await songMenu(browser,'b');
    for (const control of ['color','del']) {
      assert.equal(await js(`document.querySelector('[data-testid="folder-${control}-b"]').getBoundingClientRect().right<=innerWidth`),true);
    }
    assert.ok(await js(`document.querySelector(".lc-songmenu").getBoundingClientRect().left >= ${card('b')}.getBoundingClientRect().right`));
    await click(browser,'[data-testid="song-menu-lock"]');
    await until(`${card('b')}.classList.contains("song-locked") && ${card('b')}.querySelector(".lc-oval").disabled`);
    assert.ok(await js('!!document.querySelector(".cueinsp[inert]")'));
    assert.match(await js(`${card('a')}.textContent`),/Đang phát/);
    await songMenu(browser,'b');
    assert.equal(await js('document.querySelectorAll(".lc-songmenu button:disabled").length'),2);
    assert.ok(await js(`document.querySelector(".lc-songmenu").getBoundingClientRect().left >= ${card('b')}.getBoundingClientRect().right`));
    await click(browser,'[data-testid="song-menu-lock"]');
    await until(`!${card('b')}.querySelector(".lc-oval").disabled`);

    await click(browser,'[data-testid="folder-name-a"]');
    await until(`!!${label('viewing','a')} && !${label('viewing','b')}`);
    assert.match(await js(`${card('a')}.textContent`), /Đang phát.*Đang xem/);
    assert.deepEqual((await appearance('a')).slice(0,2), ['song-playing-pulse', purple]);
    for (const kind of ['playing', 'viewing']) {
      assert.equal(await js(`${label(kind,'a')}.getBoundingClientRect().right <= ${card('a')}.getBoundingClientRect().right`), true);
    }

    await click(browser,'.tb2.pause');
    await until(`!!${label('paused','a')}`);
    assert.doesNotMatch(await js(`${card('a')}.textContent`), /Đang phát/);
    assert.match(await js(`${card('a')}.textContent`), /Tạm dừng.*Đang xem/);
    assert.deepEqual(await appearance('a'), ['none',purple,'#bd95fa','4px','rgb(255, 218, 85)']);
    assert.equal(await js(`getComputedStyle(${label('paused','a')}).color`), 'rgb(255, 218, 119)');

    await click(browser,'[data-testid="folder-name-b"]');
    await until(`!!${label('viewing','b')} && !${label('viewing','a')}`);
    assert.deepEqual(await appearance('a'), ['none',purple,'#bd95fa','4px','rgb(255, 218, 85)']);
    assert.deepEqual(await appearance('b'), ['none',teal,'#75d6c0','4px','rgb(255, 177, 62)']);
    assert.match(await js(`${card('a')}.textContent`), /Tạm dừng/);

    await click(browser,'.tb2.stop');
    await until(`!${label('paused','a')}`);
    assert.doesNotMatch(await js(`${card('a')}.textContent`), /Đang phát|Tạm dừng/);
    const [idleAnimation,idleBackground] = await appearance('a');
    assert.equal(idleAnimation,'none');
    // A browser may report the default medium width even with no visible outline.
    assert.deepEqual(await js(`(() => {
      const css = getComputedStyle(${card('a')});
      return [css.outlineStyle,css.borderTopWidth,css.borderTopStyle];
    })()`),['none','1px','solid']);
    assert.equal(idleBackground,purple);
    await songMenu(browser,"a");
    await click(browser,'[data-testid="folder-color-a"]');
    await click(browser,'[data-testid="palette-a"] i:first-child');
    await until(`getComputedStyle(${card('a')}).getPropertyValue('--song-color').trim() === '#4aa3e0'`);
    assert.notEqual((await appearance('a'))[1],purple);
    assert.equal((await appearance('b'))[1],teal);
    assert.match(await js(`${card('b')}.textContent`), /Đang xem/);
  },1280,720,`(${convertMock})(false,"song-status")`));

test('timeline Follow scrolls during playback of the viewed song only', () =>
  withBrowser(async browser => {
    const { js, until } = browser;
    const follow = '[data-testid="timeline-follow"]';
    const pressed = `document.querySelector('${follow}')?.getAttribute('aria-pressed')`;
    const scroll = 'Number(document.querySelector(".tlhud").dataset.scroll)';
    const frame = async (value, timecode) => {
      await js(`window.setSongFrame(${value}, '${timecode}')`);
      await until(`document.querySelector('[data-testid=tc-big]').textContent === '${timecode}'`);
    };

    await until('!!document.querySelector("[data-testid=folder-name-a]")');
    assert.equal(await js(pressed), 'false');
    await click(browser, '[data-testid="folder-name-a"]');
    await until('!!document.querySelector("[data-testid=folder-viewing-a]")');
    await frame(600, '00:00:20:00');
    assert.equal(await js(scroll), 0);

    await click(browser, follow);
    await until(`${pressed} === 'true' && ${scroll} > 0`);
    const beforeSwitch = await js(scroll);
    await click(browser, '[data-testid="folder-name-b"]');
    await until('!!document.querySelector("[data-testid=folder-viewing-b]")');
    await frame(1200, '00:00:40:00');
    assert.equal(await js(scroll), beforeSwitch);

    await click(browser, '.tb2.play');
    await until(`${scroll} > ${beforeSwitch}`);
    await frame(1800, '00:01:00:00');
    const beforePause = await js(scroll);
    assert.ok(beforePause > beforeSwitch);
    await click(browser, '.tb2.pause');
    await until('!!document.querySelector("[data-testid=folder-paused-b]")');
    await frame(2400, '00:01:20:00');
    assert.equal(await js(scroll), beforePause);

    await click(browser, follow);
    await click(browser, '.tb2.play');
    await frame(3000, '00:01:40:00');
    assert.equal(await js(pressed), 'false');
    assert.equal(await js(scroll), beforePause);
  },1280,720,`(${convertMock})(false,"song-status")`));

test('each song offset is editable by timecode without selecting that song', () =>
  withBrowser(async ({js, until, call}) => {
    const selector = '[data-testid="offset-a"]';
    await until('!!document.querySelector("[data-testid=folder-viewing-b]")');
    assert.equal(await js(`document.querySelector('${selector}').tagName`), 'INPUT');
    const type = async (value, key) => {
      await js(`(() => {
        const input = document.querySelector('${selector}');
        input.focus();
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(input, ${JSON.stringify(value)});
        input.dispatchEvent(new Event('input', { bubbles: true }));
      })()`);
      await call('Input.dispatchKeyEvent', {type:'keyDown',key,code:key,windowsVirtualKeyCode:key==='Enter'?13:27});
      await call('Input.dispatchKeyEvent', {type:'keyUp',key,code:key,windowsVirtualKeyCode:key==='Enter'?13:27});
    };
    await type('00:01:00:00', 'Enter');
    await until('window.songOffsetEdits.length === 1');
    assert.deepEqual(await js('window.songOffsetEdits'), [{id:'a',timecode:'00:01:00:00'}]);
    await until(`document.querySelector('${selector}').value === '00:01:00:00'`);
    assert.equal(await js('!!document.querySelector("[data-testid=folder-viewing-b]")'), true);

    await type('00:02:00:00', 'Escape');
    assert.equal(await js(`document.querySelector('${selector}').value`), '00:01:00:00');
    assert.equal(await js('window.songOffsetEdits.length'), 1);

    await type('00:01:00:30', 'Enter');
    await until(`document.querySelector('${selector}').getAttribute('aria-invalid') === 'true'`);
    assert.equal(await js('window.songOffsetEdits.length'), 1);
  },1280,720,`(${convertMock})(false,"song-status")`));

test('toolbar LTC uses a configured input and returns to manual transport when switched off', () =>
  withBrowser(async ({js, until, call}) => {
    const button = '[data-testid="ltc-toggle"]';
    const label = `document.querySelector('${button}')?.textContent`;
    await until(`${label}?.includes('LTC TẮT')`);
    await js(`document.querySelector('${button}').click()`);
    await until(`${label}?.includes('CHỜ LTC')`);
    assert.deepEqual(await js('window.ltcCalls'), [['start', {device:'Stage LTC', chase:true}]]);
    assert.equal(await js('document.querySelector(".tb2.play").disabled'), true);

    await call('Input.dispatchKeyEvent', {type:'keyDown',key:' ',code:'Space',windowsVirtualKeyCode:32});
    await call('Input.dispatchKeyEvent', {type:'keyUp',key:' ',code:'Space',windowsVirtualKeyCode:32});
    assert.equal(await js('window.ltcManualPlays'), 0);

    await js('window.ltcSignal = true');
    await until(`${label}?.includes('ĐANG NHẬN LTC')`);
    assert.equal(await js('document.querySelector(".tvbar").getBoundingClientRect().right <= innerWidth'), true);
    await js('window.ltcSignal = false');
    await until(`${label}?.includes('CHỜ LTC')`);

    await js(`document.querySelector('${button}').click()`);
    await until(`${label}?.includes('LTC TẮT') && !document.querySelector(".tb2.play").disabled`);
    assert.deepEqual(await js('window.ltcCalls'), [['start', {device:'Stage LTC', chase:true}], ['stop']]);
  }, 900, 560, `(${convertMock})(false,"ltc-toolbar")`));

test('toolbar waveform shows the actual LTC input even while waiting for a decoded frame', () =>
  withBrowser(async ({js, until}) => {
    const toggle = '[data-testid="ltc-toggle"]';
    const wave = '[data-testid="ltc-waveform"]';
    const points = `document.querySelector('${wave} polyline')?.getAttribute('points')`;
    await until(`!!document.querySelector('${wave}')`);
    assert.equal(await js(points), undefined);
    await js(`document.querySelector('${toggle}').click()`);
    await until(`document.querySelector('${toggle}').textContent.includes('CHỜ LTC')`);
    await js('window.ltcSamples = [0, -0.03, 0.02, 0]');
    await until(`!!${points} && document.querySelector('${wave}').textContent.includes('3%')`);
    const values = (await js(points)).split(' ').map(pair => Number(pair.split(',')[1]));
    assert.ok(values[1] > values[0] && values[2] < values[0]);
    assert.equal(await js(`document.querySelector('${toggle}').nextElementSibling.matches('${wave}')`), true);
    assert.equal(await js('document.querySelector("[data-testid=auto-trigger-icon]").textContent.trim()'), '⚡');
    assert.equal(await js('document.documentElement.scrollWidth'), 900);
    await js(`document.querySelector('${toggle}').click()`);
    await until(`! ${points}`);
  },900,560,`(${convertMock})(false,"ltc-toolbar")`));

test('desktop surfaces suppress the webview menu while text fields keep their edit menu', () =>
  withBrowser(async ({js, until}) => {
    await until('!!document.querySelector("[data-testid=ltc-toggle]")');
    assert.deepEqual(await js(`(() => {
      const rightClick = (element) => element.dispatchEvent(
        new MouseEvent('contextmenu', {bubbles: true, cancelable: true, button: 2})
      );
      const input = document.createElement('input');
      document.body.append(input);
      return [rightClick(document.querySelector('[data-testid=ltc-toggle]')), rightClick(input)];
    })()`), [false, true]);
  }));

test('toolbar LTC opens input setup when several devices are available and none is selected', () =>
  withBrowser(async ({js, until}) => {
    await until('!!document.querySelector("[data-testid=ltc-toggle]")');
    await js('document.querySelector("[data-testid=ltc-toggle]").click()');
    await until('!!document.querySelector("[data-testid=ltc-device] option[value=Backup]")');
    assert.deepEqual(await js('window.ltcCalls'), []);
    await js(`(() => {
      const input = document.querySelector('[data-testid="ltc-device"]');
      input.value = 'Backup';
      input.dispatchEvent(new Event('change', {bubbles:true}));
    })()`);
    await until('!document.querySelector("[data-testid=ltc-start]").disabled');
    await js('document.querySelector("[data-testid=ltc-start]").click()');
    await until('document.querySelector("[data-testid=ltc-toggle]").textContent.includes("CHỜ LTC")');
    assert.deepEqual(await js('window.ltcCalls'),
      [['device', {device:'Backup'}], ['start', {device:'Backup', chase:true}]]);
  }, 1280, 720, `(${convertMock})(false,"ltc-setup")`));

test('song sidebar bulk Cue button folds every song and preserves individual toggles', () =>
  withBrowser(async browser => {
    const {js,until} = browser;
    const cue = id => `document.querySelector('[data-testid="cue-row-${id}"]')`;
    const bulk = '[data-testid="lc-toggle-cues"]';
    await until(`!!${cue('intro')} && !!${cue('lights')}`);
    assert.equal(await js(`document.querySelector('${bulk}')?.textContent`), 'Thu gọn Cue');
    assert.equal(await js(`(() => {
      const bulk = document.querySelector('${bulk}').getBoundingClientRect();
      const add = document.querySelector('[data-testid="lc-add-cue"]').getBoundingClientRect();
      return bulk.top >= add.bottom && bulk.height < add.height;
    })()`), true);

    await click(browser,'[data-testid="folder-tri-a"]');
    await until(`!${cue('intro')} && !!${cue('lights')}`);
    await click(browser,bulk);
    await until(`!${cue('intro')} && !${cue('lights')}`);
    assert.equal(await js(`document.querySelector('${bulk}').textContent`), 'Mở tất cả Cue');
    for (const id of ['offset-a', 'offset-b', 'folder-playing-a', 'folder-viewing-b']) {
      assert.equal(await js(`!!document.querySelector('[data-testid="${id}"]')`), true);
    }
    await click(browser,'[data-testid="folder-tri-a"]');
    await until(`!!${cue('intro')} && !${cue('lights')}`);
    await click(browser,bulk);
    await until(`!${cue('intro')} && !${cue('lights')}`);
    await click(browser,bulk);
    await until(`!!${cue('intro')} && !!${cue('lights')}`);
  },1280,720,`(${convertMock})(false,"song-status")`));

test('Space on the bulk Cue button folds lists without changing playback', () =>
  withBrowser(async ({js,call,until}) => {
    await until('!!document.querySelector("[data-testid=cue-row-intro]") && !!document.querySelector("[data-testid=folder-playing-a]")');
    await js('document.querySelector("[data-testid=lc-toggle-cues]").focus()');
    await call('Input.dispatchKeyEvent',{type:'keyDown',key:' ',code:'Space',windowsVirtualKeyCode:32});
    await call('Input.dispatchKeyEvent',{type:'keyUp',key:' ',code:'Space',windowsVirtualKeyCode:32});
    assert.deepEqual(await js(`[
      document.querySelector('[data-testid=lc-toggle-cues]').textContent,
      !!document.querySelector('[data-testid=folder-playing-a]'),
      !!document.querySelector('[data-testid=cue-row-intro]')
    ]`), ['Mở tất cả Cue', true, false]);
  },1280,720,`(${convertMock})(false,"song-status")`));

test('Cue search results do not allow changing the hidden song fold state', () =>
  withBrowser(async browser => {
    const {js,call,until} = browser;
    await until('!!document.querySelector("[data-testid=cue-row-intro]")');
    await click(browser,'[data-testid=lc-search-toggle]');
    await until('document.activeElement?.dataset.testid === "lc-search"');
    await call('Input.insertText',{text:'Intro'});
    await until('!!document.querySelector("[data-testid=sr-intro]")');
    assert.equal(await js('document.querySelector("[data-testid=lc-toggle-cues]").disabled'), true);
  },1280,720,`(${convertMock})(false,"song-status")`));

test('song reorder tracks the visible insertion line when the playing card shrinks', () =>
  withBrowser(async (browser) => {
    const {js,until} = browser;
    const mid = () => js(`(() => {
      const r = document.querySelector('[data-testid="folder-a"]').getBoundingClientRect();
      return (r.top + r.bottom) / 2;
    })()`);
    await until('!!document.querySelector("[data-testid=folder-playing-a]")');
    const before = await mid();
    await js(`(() => {
      const grip = document.querySelector('[data-testid="folder-grip-b"]');
      // Synthetic events have no live pointer to capture.
      grip.setPointerCapture = () => {};
      grip.dispatchEvent(new PointerEvent('pointerdown', {bubbles:true,clientY:grip.getBoundingClientRect().top}));
    })()`);
    await click(browser,'.tb2.stop');
    await until('!document.querySelector("[data-testid=folder-playing-a]")');
    const dropY = (before + await mid()) / 2;
    await js(`document.querySelector('[data-testid="folder-grip-b"]').dispatchEvent(new PointerEvent('pointermove', {bubbles:true,clientY:${dropY}}))`);
    await until('!!document.querySelector(".lc-dropline")');
    assert.equal(await js(`document.querySelector('.lc-dropline').getBoundingClientRect().top > ${dropY}`), true);
    await js(`document.querySelector('[data-testid="folder-grip-b"]').dispatchEvent(new PointerEvent('pointerup', {bubbles:true,clientY:${dropY}}))`);
  },1280,720,`(${convertMock})(false,"song-status")`));


test('OSC labels show blue opacity above the curve, compact clip positions and full hover text', () =>
  withBrowser(async ({js,call,until}) => {
    await until('window.painted.some(x=>x[0]==="L12:2")');
    assert.equal(await js('window.painted.some(x=>x[0]==="Opacity" && x[1]==="#99d5ff")'),true);
    assert.equal(await js('window.painted.some(x=>x[0]==="Layer 2 · ")'),true);
    assert.equal(await js('window.painted.some(x=>x[0]==="L12:1")'),true);
    const pos = await js(`(() => {
      const r=document.querySelector('[data-testid=timeline-canvas]').getBoundingClientRect();
      return {x:r.left+74+68*Number(document.querySelector('.tlhud').dataset.zoom),y:r.top+40};
    })()`);
    await call('Input.dispatchMouseEvent',{type:'mouseMoved',...pos});
    await until('document.querySelector("[data-testid=timeline-canvas]").title.includes("/composition/layers/12/clips/1/connect")');
    for(const type of ['mousePressed','mouseReleased']) await call('Input.dispatchMouseEvent',{type,button:'left',clickCount:1,...pos});
    await until('document.querySelector("[data-testid=cue-name]")?.value==="Layer 12 · Clip 1"');
    assert.deepEqual(await js('Array.from(document.querySelectorAll(".cueinsp-chips i"),e=>e.innerText)'),['Layer 12','Clip 1']);
  }, 1280,840,`(${convertMock})(false,"osc-labels")`));

test('Float cue edits a keyframe on the timeline and opens a larger Inspector graph', () =>
  withBrowser(async ({js,call,until}) => {
    const mouse = (type,x,y,buttons) => call('Input.dispatchMouseEvent',{
      type, x, y, buttons, button:type === 'mouseMoved' ? 'none' : 'left', clickCount:1
    });
    await until('document.querySelector(".tlhud span")?.textContent.startsWith("1 lần")');
    const {x,y,centerX,labelY} = await js(`(() => {
      const hud = document.querySelector('.tlhud');
      const rect = document.querySelector('[data-testid=timeline-canvas]').getBoundingClientRect();
      const zoom = Number(hud.dataset.zoom), h = Number(hud.dataset.rowh);
      const left = rect.left+74+10*zoom;
      const top = rect.top+26;
      return {x:left+8+(30*zoom-16)*20/29, y:top+18+(h-7-18)*.4,
        centerX:left+30*zoom/2, labelY:top+10};
    })()`);
    await mouse('mousePressed',centerX,labelY,1);
    await mouse('mouseReleased',centerX,labelY,0);
    await until('!!document.querySelector("[data-testid=envelope-editor]")');
    await mouse('mousePressed',x,y,1);
    await mouse('mouseMoved',x-8,y-6,1);
    assert.equal(await js('window.envelopeCommits.length'),0);
    await mouse('mouseReleased',x-8,y-6,0);
    await until('window.envelopeCommits.length===1');
    assert.equal(await js('window.envelopeCommits[0][1].at'),18);
    assert(await js('window.envelopeCommits[0][1].value_milli')>700);
    const inlineHeight = await js('document.querySelector("[data-testid=envelope-editor]").clientHeight');
    await js('document.querySelector("[data-testid=envelope-expand]").click()');
    await until('!!document.querySelector("dialog[open] [data-testid=envelope-editor]")');
    assert(await js('document.querySelector("dialog [data-testid=envelope-editor]").clientHeight')>inlineHeight);
    const point = await js(`(() => {
      const r = document.querySelector('dialog [data-testid=envelope-editor] circle').getBoundingClientRect();
      return {x:r.left+r.width/2,y:r.top+r.height/2};
    })()`);
    await mouse('mousePressed',point.x,point.y,1);
    await mouse('mouseReleased',point.x,point.y,0);
    assert.equal(await js('window.envelopeCommits.length'),1);
    const slider = await js(`(() => {
      const r = document.querySelector('dialog input[type=range]').getBoundingClientRect();
      return {x:r.left+r.width*.6,y:r.top+r.height/2};
    })()`);
    await mouse('mousePressed',slider.x,slider.y,1);
    await mouse('mouseReleased',slider.x,slider.y,0);
    await until('window.envelopeCommits.length===2');
    assert(await js('window.envelopeCommits[1][0].value_milli')>500);
    const edge = await js(`(() => {
      const graph = document.querySelector('dialog [data-testid=envelope-editor]');
      const p = graph.querySelectorAll('circle')[1].getBoundingClientRect();
      return {x:p.x+p.width/2,y:p.y+p.height/2, outside:graph.getBoundingClientRect().top-8};
    })()`);
    await mouse('mousePressed',edge.x,edge.y,1);
    await mouse('mouseMoved',edge.x,edge.y-10,1);
    await mouse('mouseMoved',edge.x,edge.outside,1);
    assert.equal(await js('window.envelopeCommits.length'),2);
    await mouse('mouseReleased',edge.x,edge.outside,0);
    await until('window.envelopeCommits.length===3');
    assert.equal(await js('window.envelopeCommits[2][1].value_milli'),1000);
  },1280,840,`(${convertMock})(false,"envelope-direct")`));

test('F08 double-click removes a point and the next empty click adds one', () =>
  withBrowser(async ({js,call,until,wait}) => {
    const mouse = async (x,y,clickCount=1) => {
      await call('Input.dispatchMouseEvent',{type:'mousePressed',button:'left',x,y,clickCount});
      await call('Input.dispatchMouseEvent',{type:'mouseReleased',button:'left',x,y,clickCount});
    };
    await until('Number(document.querySelector(".tlhud")?.dataset.zoom)>0');
    const block = await js(`(() => {
      const wrap=document.querySelector('.tlhud');
      const rect=wrap.parentElement.querySelector('canvas').getBoundingClientRect();
      return {x:rect.left+74+22*Number(wrap.dataset.zoom),y:rect.top+40};
    })()`);
    await mouse(block.x,block.y);
    await until('!!document.querySelector("[data-testid=envelope-editor] circle")');
    const point = await js(`(() => {
      const rect=document.querySelector('[data-testid=envelope-editor] circle').getBoundingClientRect();
      return {x:rect.x+rect.width/2,y:rect.y+rect.height/2};
    })()`);
    await mouse(point.x,point.y);
    await mouse(point.x,point.y,2);
    await until('window.envelopeCommits.some(points=>points.length===1)');
    await until('document.querySelectorAll("[data-testid=envelope-editor] circle").length===1');
    const empty = await js(`(() => {
      const rect=document.querySelector('[data-testid=envelope-editor]').getBoundingClientRect();
      return {x:rect.x+rect.width*0.5,y:rect.y+rect.height*0.35};
    })()`);
    await mouse(empty.x,empty.y);
    await wait(200);
    assert.equal(await js('window.envelopeCommits.at(-1).length'),2);
  },1280,720,`(${convertMock})(false,"envelope")`));

test('timeline context actions target the clicked cue and paste at the clicked V4 frame', () =>
  withBrowser(async ({js,call,until}) => {
    await until('document.querySelector(".tlhud span")?.textContent.startsWith("2 lần")');
    const spot = (frame, lane) => js(`(() => {
      const hud = document.querySelector('.tlhud');
      const zoom = Number(hud.dataset.zoom);
      const canvas = document.querySelector('[data-testid=timeline-canvas]').getBoundingClientRect();
      return {x:canvas.left+74+(${frame}-Number(hud.dataset.scroll))*zoom,
        y:canvas.top+26+${lane}*Number(hud.dataset.rowh)+10};
    })()`);
    const press = async (point, button) => {
      await call('Input.dispatchMouseEvent', {type:'mouseMoved', ...point});
      await call('Input.dispatchMouseEvent', {type:'mousePressed', ...point, button, clickCount:1});
      await call('Input.dispatchMouseEvent', {type:'mouseReleased', ...point, button, clickCount:1});
    };
    const menu = async (frame, lane, action) => {
      await press(await spot(frame, lane), 'right');
      await until(`document.querySelector("[data-testid=menu-${action}]")?.disabled === false`);
      const point = await js(`(() => {
        const r = document.querySelector('[data-testid=menu-${action}]').getBoundingClientRect();
        return { x:r.left+r.width/2, y:r.top+r.height/2 };
      })()`);
      await press(point, 'left');
    };
    await press(await spot(20, 1), 'left');
    await menu(65, 1, 'copy');
    await until('window.contextCalls.length === 1');
    await menu(123, 0, 'paste');
    await until('window.contextCalls.length === 2');
    await js('window.lockContextLane = true');
    await menu(130, 0, 'paste');
    await until('document.querySelector("[data-testid=status]").textContent.includes("Làn V4 đang khóa")');
    for (const [index, action] of ['duplicate', 'cut', 'delete'].entries()) {
      await menu(65, 1, action);
      await until(`window.contextCalls.length === ${index + 4}`);
    }
    assert.deepEqual(await js('window.contextCalls'), [
      ['clips_copy',{ids:['other-block']}],
      ['clips_paste',{frame:123,track:'v4',song:'main'}],
      ['clips_paste',{frame:130,track:'v4',song:'main'}],
      ['clips_duplicate',{ids:['other-block']}],
      ['clips_cut',{ids:['other-block']}],
      ['clips_delete',{ids:['other-block']}],
    ]);
  },1440,840,`(${convertMock})(false,"context-edit")`));

test('the simplified menu can select audio and cues in the viewed song together', () =>
  withBrowser(async (browser) => {
    const { js, until } = browser;
    await until('document.querySelector(".tlhud")?.dataset.audio === "1"');
    const menus = await js('Array.from(document.querySelectorAll(".menus .mtop"), button => button.firstChild.textContent)');
    assert.deepEqual(menus, ['File', 'Chỉnh sửa', 'Xem', 'Công cụ']);
    assert.equal(await js('!!document.querySelector("[data-testid=mini-toggle]")'), true);
    const chooseEdit = async (label) => {
      await js('document.querySelector("[data-testid=edit-menu]").previousElementSibling.click()');
      await js(`Array.from(document.querySelectorAll('[data-testid=edit-menu] button'))
        .find(button => button.querySelector('.lbl').firstChild.textContent === ${JSON.stringify(label)}).click()`);
    };
    await chooseEdit('Chọn tất cả');
    await chooseEdit('Sao chép clip');
    await until('window.contextCalls.length === 1');
    assert.deepEqual(await js('window.contextCalls'), [['clips_copy', {ids:['env-block', 'audio-main']}]]);
    await js("window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Delete', bubbles: true }))");
    await until('window.contextCalls.length === 2');
    assert.deepEqual(await js('window.contextCalls[1]'), ['clips_delete', {ids:['audio-main'], audioOnly:true}]);
  }, 1280, 800, `(() => {
    (${convertMock})(false, "envelope");
    const invoke = window.__TAURI_INTERNALS__.invoke;
    window.__TAURI_INTERNALS__.invoke = async (command, args) => {
      const result = await invoke(command, args);
      if (command === 'full_snapshot' || command === 'cues') {
        result.clips = ['main', 'other'].map(folder => ({
          id: 'audio-' + folder, folder_id: folder, media_id: 'song', track: 'a1',
          start_frame: 30, duration_frames: 90, source_in_secs: 0, name: 'Nhạc thử',
        }));
        result.instances = [...result.instances, {...result.instances[0], id:'cue-other', folder_id:'other'}];
      }
      return result;
    };
  })()`));

test('U03 keeps a timeline menu inside the right and bottom edges', () =>
  withBrowser(async ({js,call,until}) => {
    const anchor = await js(`(() => {
      const canvas = document.querySelector('[data-testid=timeline-canvas]');
      const bounds = canvas.closest('.timeline').getBoundingClientRect();
      const x = bounds.right-3;
      const y = bounds.bottom-3;
      canvas.dispatchEvent(new MouseEvent('contextmenu',{bubbles:true,clientX:x,clientY:y,button:2}));
      return {x,y};
    })()`);
    const selector = '[data-testid=timeline-menu]';
    await until(`!!document.querySelector('${selector}')`);
    const { menu, timeline } = await js(`(() => {
      const el = document.querySelector('${selector}');
      return {menu:el.getBoundingClientRect().toJSON(),timeline:el.parentElement.getBoundingClientRect().toJSON()};
    })()`);
    assert.ok(menu.right <= anchor.x && menu.bottom <= anchor.y, JSON.stringify({menu,anchor}));
    assert.ok(menu.left >= timeline.left && menu.top >= timeline.top);
    await call('Input.dispatchKeyEvent',{type:'keyDown',key:'Escape',code:'Escape',windowsVirtualKeyCode:27});
    await until(`!document.querySelector('${selector}')`);
  }));

for (const [width,height] of [[900,560],[1280,720],[1440,850]]) {
  test(`U02 fits root and essential controls at ${width}×${height}`, () =>
    withBrowser(async ({js}) => {
      const result = await js(`(() => {
        const selectors = {
          Play: '.tb2.play', Stop: '.tb2.stop', connection: '[data-testid=status]',
          MIDI: '[data-testid=rec-toggle]', Save: '[data-testid=toolbar-save]',
          Pin: '[data-testid=main-pin]',
          nudge: '[data-testid=playhead-nudge-plus-1]', gain: '[data-testid=master-gain]',
        };
        const boxes = Object.fromEntries(Object.entries(selectors).map(([name,selector]) =>
          [name,document.querySelector(selector)?.getBoundingClientRect().toJSON() ?? null]));
        const widths = ['html','#root','.app'].map(selector=>document.querySelector(selector).scrollWidth);
        return {boxes,widths};
      })()`);
      assert.deepEqual(result.widths, [width,width,width]);
      for (const [name,box] of Object.entries(result.boxes)) {
        assert.ok(box && box.width>0 && box.height>0 && box.left>=0 && box.top>=0
          && box.right<=width && box.bottom<=height, `${name}: ${JSON.stringify(box)}`);
      }
    },width,height));
}

test('the main toolbar pin replaces its timecode and toggles the main window', () =>
  withBrowser(async browser => {
    const { js, until } = browser;
    const pin = '[data-testid="main-pin"]';
    const pressed = `document.querySelector('${pin}')?.getAttribute('aria-pressed')`;
    assert.equal(await js(pressed), 'false');
    assert.equal(await js('!!document.querySelector(".topbars .opt-tc")'), false);
    assert.equal(await js(`document.querySelector('${pin}').nextElementSibling.dataset.testid`), 'mini-toggle');
    await click(browser, pin);
    await until(`${pressed} === 'true'`);
    await click(browser, pin);
    await until(`${pressed} === 'false'`);
    assert.deepEqual(await js('window.mainPinCalls'), [true, false]);
    assert.equal(await js('!!document.querySelector("[data-testid=tc-big]")'), true);
  },900,560,`(${convertMock})(false,"song-status")`));

test('LINE nudges by signed seconds without toggling playback', () =>
  withBrowser(async browser => {
    const {js,call,until} = browser;
    await until('!!document.querySelector("[data-testid=folder-playing-a]")');
    for (const [i, id, seconds] of [
      [1,'minus-1',-1], [2,'minus-0-6',-0.6], [3,'minus-0-4',-0.4], [4,'minus-0-2',-0.2],
      [5,'plus-0-2',0.2], [6,'plus-0-4',0.4], [7,'plus-0-6',0.6], [8,'plus-1',1],
    ]) {
      const {x,y} = await js(`(() => {
        const el = document.querySelector('[data-testid=lane-toolbar] [data-testid=playhead-nudge-${id}]');
        const r = el.getBoundingClientRect();
        return {x:r.x+r.width/2,y:r.y+r.height/2};
      })()`);
      await call('Input.dispatchMouseEvent',{type:'mousePressed',button:'left',x,y,clickCount:1});
      await call('Input.dispatchMouseEvent',{type:'mouseReleased',button:'left',x,y,clickCount:1});
      await until(`window.nudges?.length === ${i}`);
      assert.equal(await js(`window.nudges[${i - 1}]`), seconds);
    }
    await js('document.querySelector("[data-testid=playhead-nudge-plus-0-6]").focus()');
    await call('Input.dispatchKeyEvent',{type:'keyDown',key:' ',code:'Space',windowsVirtualKeyCode:32});
    await call('Input.dispatchKeyEvent',{type:'keyUp',key:' ',code:'Space',windowsVirtualKeyCode:32});
    await until('window.nudges?.length === 9');
    assert.equal(await js('!!document.querySelector("[data-testid=folder-playing-a]")'), true);
    await click(browser,'.tb2.stop');
    await until('!document.querySelector("[data-testid=folder-playing-a]")');
    await click(browser,'[data-testid=playhead-nudge-plus-0-6]');
    await until('window.nudges?.length === 10');
    assert.equal(await js('window.nudges[9]'), 0.6);
    assert.equal(await js('!!document.querySelector("[data-testid=folder-playing-a]")'), false);
  },900,560,`(${convertMock})(false,"song-status")`));

test('timeline can draw repeatedly when the active song has no saved lanes', () =>
  withBrowser(async ({ js, until, wait }) => {
    await until('document.querySelector("[data-testid=who]")?.textContent.includes("Tiết Mục Chính")');
    const sample = '[data-testid=draw-ms]';
    await until(`Number(document.querySelector('${sample}')?.textContent) > 0`);
    await js('window.setSongFrame(300, "00:00:10:00")');
    await until('document.querySelector("[data-testid=tc-big]")?.textContent === "00:00:10:00"');
    await wait(100);
    assert.equal(await js('!!document.querySelector(".timeline canvas")'), true);
  }, 1280, 800, `(() => {
    // Different draw durations on each render expose a synchronous update loop
    // even on browsers that round real timings to the same value.
    let tick = 0;
    performance.now = () => (++tick) ** 2 / 100;
    (${convertMock})(false, "song-status");
  })()`));

test('Bám nhạc starts and stops AUX and Mic separately and only reports a difference', () =>
  withBrowser(async browser => {
    const { js, until } = browser;
    const aux = '[data-testid="audio-follow-aux"]';
    const mic = '[data-testid="audio-follow-mic"]';
    const pressed = (selector, value) => `document.querySelector('${selector}')?.getAttribute('aria-pressed') === '${value}'`;
    assert.equal(await js(pressed(aux, false)), true);
    assert.equal(await js(pressed(mic, false)), true);
    assert.deepEqual(await js('window.followRequests'), []);
    await click(browser, aux);
    await until(pressed(aux, true));
    await click(browser, mic);
    await until(pressed(mic, true));
    const requests = await js('window.followRequests');
    assert.deepEqual(requests.map(({source,device,channel,clipId}) => [source,device,channel,clipId]),
      [['aux','USB AUX',1,'reference'], ['mic','MacBook Microphone',1,'reference']]);
    const order = await js(`Array.from(document.querySelectorAll('.midirecbar [data-testid^="audio-follow-"]'))
      .map(element => element.dataset.testid)`);
    assert.deepEqual(order.slice(0, 4), [
      'audio-follow-auto', 'audio-follow-aux', 'audio-follow-mic', 'audio-follow-settings-toggle',
    ]);
    assert.equal(await js('document.querySelector("[data-testid=audio-follow-last-aux]")?.textContent'), '−2.300 s');
    assert.equal(await js('document.querySelector("[data-testid=audio-follow-last-mic]")?.textContent'), '+1.750 s');
    await js('window.loseMicMatch()');
    await until('document.querySelector("[data-testid=audio-follow-status-mic]")?.title.includes("Chưa khớp trong ±10 giây")');
    assert.match(await js('document.querySelector("[data-testid=audio-follow-status-mic]").title'), /12.420.*\+1.750/);
    assert.equal(await js('document.querySelector(".tb2.play").classList.contains("on")'), false);
    await click(browser, aux);
    await until(pressed(aux, false));
    assert.equal(await js('!!document.querySelector("[data-testid=audio-follow-last-aux]")'), false);
    assert.equal(await js(pressed(mic, true)), true);
  },900,560,`(${convertMock})(false,"audio-follow")`));

test('Bám nhạc applies a signed correction manually and Auto Bám is opt-in', () =>
  withBrowser(async browser => {
    const { js, until, call } = browser;
    const auto = 'document.querySelector("[data-testid=audio-follow-auto]")';
    const apply = 'document.querySelector(".lane-nudge [data-testid=audio-follow-apply]")';
    await until('document.querySelector("[data-testid=who]")?.textContent.includes("Fixture")');
    assert.equal(await js(`${auto}?.getAttribute('aria-pressed')`), 'false');
    assert.equal(await js(`${apply}?.disabled`), true);
    await click(browser, '[data-testid=audio-follow-mic]');
    await until(`!${apply}.disabled`);
    assert.match(await js(`${apply}.textContent`), /Mic.*\+1.750/);
    assert.deepEqual(await js('window.followSyncRequests'), []);
    await js(`${apply}.click()`);
    await until(`${apply}.disabled`);
    assert.deepEqual(await js('window.followSyncRequests'), [['audio_follow_apply','mic',42,1750]]);
    await click(browser, '[data-testid=audio-follow-aux]');
    await until(`!${apply}.disabled`);
    assert.match(await js(`${apply}.textContent`), /AUX.*−2.300/);
    await js(`${auto}.click()`);
    await until(`${auto}.getAttribute('aria-pressed') === 'true'`);
    await js(`${auto}.focus()`);
    await call('Input.dispatchKeyEvent', { type:'keyDown', key:' ', code:'Space', windowsVirtualKeyCode:32 });
    await call('Input.dispatchKeyEvent', { type:'keyUp', key:' ', code:'Space', windowsVirtualKeyCode:32 });
    await until(`${auto}.getAttribute('aria-pressed') === 'false'`);
    assert.deepEqual(await js('window.followSyncRequests.slice(1)'), [
      ['audio_follow_set_auto',true], ['audio_follow_set_auto',false],
    ]);
  }, 1280, 800, `(${convertMock})(false,"audio-follow-sync")`));

test('Bám nhạc changes the search range while measuring and reports subframe sync', () =>
  withBrowser(async browser => {
    const { js, until } = browser;
    await until('document.querySelector("[data-testid=who]")?.textContent.includes("Fixture")');
    await click(browser, '[data-testid=audio-follow-mic]');
    await click(browser, '[data-testid=audio-follow-settings-toggle]');
    const field = 'document.querySelector("[data-testid=audio-follow-range]")';
    const apply = 'document.querySelector("[data-testid=audio-follow-apply]")';
    const meter = 'document.querySelector("[data-testid=audio-follow-status-mic]")';
    assert.equal(await js(`${field}?.value`), '10');
    const choose = async (value) => {
      await js(`${field}.value = "${value}"; ${field}.dispatchEvent(new Event("change", { bubbles: true }))`);
      await until(`${field}.value === "${value}" && !${field}.disabled`);
    };
    await choose(20);
    await until(`${apply}.disabled`);
    await js('window.loseMicMatch()');
    await until(`${meter}.title.includes("Chưa khớp trong ±20 giây")`);
    await js('window.setMicReading(32, true)');
    await until(`${meter}.textContent.includes("Đồng bộ")`);
    assert.equal(await js(`${apply}.disabled`), true);
    await js('window.setMicReading(34, false)');
    await until(`!${apply}.disabled`);
    await choose(0);
    await js('window.setMicReading(1, true)');
    await until(`${meter}.textContent.includes("Đồng bộ")`);
    assert.equal(await js(`${apply}.disabled`), true);
    assert.deepEqual(await js('window.followRangeRequests'), [20, 0]);
  }, 1280, 800, `(${convertMock})(false,"audio-follow-sync")`));

test('FOLLOW and Bám nhạc buttons only change their border on hover', () =>
  withBrowser(async browser => {
    const { js, call, until } = browser;
    await until('document.querySelector("[data-testid=who]")?.textContent.includes("Fixture")');
    const move = (x, y) => call('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y });
    for (const name of ['timeline-follow', 'audio-follow-aux', 'audio-follow-mic']) {
      const selector = `document.querySelector('[data-testid="${name}"]')`;
      const styles = () => js(`(() => {
        const {backgroundColor, color, borderColor} = getComputedStyle(${selector});
        return {backgroundColor, color, borderColor};
      })()`);
      for (const enabled of [false, true]) {
        await move(1, 1);
        await until(`!${selector}.matches(':hover')`);
        if (enabled) {
          await js(`${selector}.click()`);
          await until(`${selector}.getAttribute('aria-pressed') === 'true'`);
        }
        const before = await styles();
        const [x, y] = await js(`(() => {
          const r = ${selector}.getBoundingClientRect();
          return [r.left + r.width / 2, r.top + r.height / 2];
        })()`);
        await move(x, y);
        await until(`${selector}.matches(':hover')`);
        const hovered = await styles();
        assert.equal(hovered.backgroundColor, before.backgroundColor, name);
        assert.equal(hovered.color, before.color, name);
        assert.notEqual(hovered.borderColor, before.borderColor, name);
      }
    }
  }, 1280, 800, `(${convertMock})(false,"audio-follow")`));

test('MIDI REC and LINE controls remain within the center at minimum window width', () =>
  withBrowser(async ({js}) => {
    const clipped = await js(`Array.from(document.querySelectorAll('.midirecbar button, .lanebar button'), el => {
      const bounds = el.closest('.midirecbar, .lanebar').getBoundingClientRect();
      const {left,right,top,bottom,width} = el.getBoundingClientRect();
      return width > 0 && left >= bounds.left && right <= bounds.right &&
        top >= bounds.top && bottom <= bounds.bottom ? null : el.dataset.testid;
    }).filter(id => id !== null)`);
    assert.deepEqual(clipped, []);
  },900,560,`localStorage.setItem('hs.sidebarWidth', JSON.stringify({left:280,right:280}));`));

test('AUTO NEXT replaces MAP, requires LIVE + END and returns the viewport to zero', () =>
  withBrowser(async ({ js, until }) => {
    const next = 'document.querySelector("[data-testid=auto-next]")';
    const end = 'document.querySelector("[data-testid=end-music]")';
    await until(`${next}?.disabled && ${next}.nextElementSibling === ${end}`);
    assert.equal(await js('document.querySelector("[data-testid=learn-map]") === null'), true);
    await js(`${end}.click()`);
    await until(`${end}.getAttribute('aria-pressed') === 'true' && ${next}.disabled`);
    await js("window.testMode='live'");
    await until(`!${next}.disabled`);
    await js(`${next}.click()`);
    await until(`${next}.getAttribute('aria-pressed') === 'true'`);
    await js(`${end}.click()`);
    await until(`${next}.disabled && ${next}.getAttribute('aria-pressed') === 'false'`);
    await js(`window.testChase=true; ${end}.click()`);
    await until(`${end}.getAttribute('aria-pressed') === 'true' && ${next}.disabled`);
    const timeline = 'document.querySelector("[data-scroll][data-zoom]")';
    await js(`document.querySelector('.timeline canvas').dispatchEvent(new WheelEvent('wheel',{deltaX:300,bubbles:true}))`);
    await until(`Number(${timeline}.dataset.scroll) > 0`);
    await js('window.advanceCount=1');
    await until(`Number(${timeline}.dataset.scroll) === 0`);
  }, 900, 560, `(${convertMock})(false,"audio-follow")`));

test('END NHẠC replaces the OSC-only button and starts off', () =>
  withBrowser(async ({ js, until }) => {
    const control = 'document.querySelector("[data-testid=end-music]")';
    assert.equal(await js(`${control}?.getAttribute('aria-pressed')`), 'false');
    assert.equal(await js('document.querySelector("[data-testid=learn-osc-only]") === null'), true);
    await js(`${control}.click()`);
    await until(`${control}.getAttribute('aria-pressed') === 'true'`);
    await js(`${control}.click()`);
    await until(`${control}.getAttribute('aria-pressed') === 'false'`);
    assert.deepEqual(await js('window.endMusicRequests'), [true, false]);
  }, 900, 560, `(${convertMock})(false,"audio-follow")`));

test('the Record lane button is only in LINE and still adds a Record lane', () =>
  withBrowser(async browser => {
    const {js,until} = browser;
    assert.equal(await js('!!document.querySelector("[data-testid=midi-rec-bar] [data-testid=add-record-lane]")'), false);
    await click(browser,'[data-testid=add-lane-r]');
    await until('window.addedLaneKind === "record"');
  },1280,720,`(${convertMock})(false,"song-status")`));

test('only the four transport buttons are 30 percent larger', () =>
  withBrowser(async ({js}) => {
    const sizes = await js(`Array.from(document.querySelectorAll('.transport2 button, [data-testid=tool-select]'), el => {
      const r = el.getBoundingClientRect(); return [Math.round(r.width), Math.round(r.height)];
    })`);
    assert.deepEqual(sizes, [[47,42],[47,42],[47,42],[47,42],[36,32]]);
  }));


async function selectOscArgsBlock({js,until}) {
  await until('document.querySelector(".tlhud")?.textContent.startsWith("1 lần · 1 cue")');
  const spot = await js(`(() => {
    const canvas = document.querySelector('[data-testid=timeline-canvas]');
    const rect = canvas.getBoundingClientRect();
    const zoom = Number(document.querySelector('.tlhud').dataset.zoom);
    return {x:rect.left+74+22*zoom,y:rect.top+40};
  })()`);
  await js(`document.querySelector('[data-testid=timeline-canvas]').dispatchEvent(new PointerEvent('pointerdown',
    {bubbles:true,clientX:${spot.x},clientY:${spot.y},button:0,pointerId:1}))`);
  await until('!!document.querySelector("[data-testid=cue-address]")');
}

test('Inspector edits OSC arguments beside the address and keeps them in view at narrow widths', () =>
  withBrowser(async browser => {
    const {js,until,call} = browser;
    await selectOscArgsBlock(browser);
    assert.equal(await js('document.querySelector("[data-testid=arg-value-0]")?.value'), '2');
    const geometry = `(() => {
      const rect = id => document.querySelector('[data-testid="'+id+'"]').getBoundingClientRect();
      const address = rect('cue-address');
      const arg = rect('arg-type-0');
      const panel = document.querySelector('.cueinsp').getBoundingClientRect();
      const contained = [...document.querySelectorAll('[data-testid=cue-args] input, [data-testid=cue-args] select, [data-testid=cue-args] button')]
        .every(el => el.getBoundingClientRect().right <= panel.right && el.getBoundingClientRect().left >= panel.left);
      return {adjacent:arg.left >= address.right && arg.top < address.bottom,
        addressRatio:address.width/panel.width,contained};
    })()`;
    let layout = await js(geometry);
    assert.ok(layout.adjacent && layout.addressRatio < 0.55 && layout.contained, JSON.stringify(layout));
    await call('Emulation.setDeviceMetricsOverride', {width:900,height:560,deviceScaleFactor:1,mobile:false});
    for (let i = 1; i <= 4; i++) {
      await click(browser,'[data-testid=arg-add]');
      await until(`!!document.querySelector("[data-testid=arg-value-${i}]")`);
    }
    layout = await js(geometry);
    assert.ok(layout.adjacent && layout.contained, JSON.stringify(layout));
    assert.deepEqual(await js('window.oscArgWrites'), Array(4).fill('env-block'));
    await click(browser,'[data-testid=cue-args-toggle]');
    await until('document.querySelector("[data-testid=cue-args-toggle]").getAttribute("aria-expanded") === "false"');
    await click(browser,'[data-testid=cue-args-toggle]');
    await until('document.querySelector("[data-testid=cue-args-toggle]").getAttribute("aria-expanded") === "true"');
    assert.equal(await js('document.querySelector("[data-testid=arg-value-4]").value'), '1');
  },1280,720,`(${convertMock})(false,"osc-args")`));

test('Inspector displays OSC floats compactly and sends the typed number to the core', () =>
  withBrowser(async browser => {
    const {js,until,call} = browser;
    await selectOscArgsBlock(browser);
    const arg = 'document.querySelector("[data-testid=arg-value-0]")';
    assert.equal(await js(`${arg}.value`), '0.37');
    assert.deepEqual(await js('window.oscArgWrites'), []);
    for (const value of ['-0.12345678', '1e-9', '0.37']) {
      await js(`${arg}.focus(); ${arg}.select()`);
      await call('Input.insertText',{text:value});
      await until(`window.oscArgWrites.at(-1) === ${Number(value)}`);
      await js(`${arg}.blur()`);
      await until(`${arg}.value === ${JSON.stringify(value)}`);
    }
  },1280,720,`(${convertMock})(false,"osc-float")`));

test('F07 Inspector commits SMPTE using the core drop-frame vectors', () =>
  withBrowser(async ({js,until,call}) => {
    const block = await js(`(() => {
      const canvas = document.querySelector('[data-testid=timeline-canvas]');
      const rect = canvas.getBoundingClientRect();
      const zoom = Number(document.querySelector('.tlhud').dataset.zoom);
      return {x:rect.left+74+22*zoom,y:rect.top+40};
    })()`);
    await js(`document.querySelector('[data-testid=timeline-canvas]').dispatchEvent(new PointerEvent('pointerdown',
      {bubbles:true,clientX:${block.x},clientY:${block.y},button:0,pointerId:1}))`);
    const selector = '[data-testid=cue-smpte]';
    await until(`!!document.querySelector('${selector}')`);
    for (const [label,frame] of [['01:00:00;00',107892],['00:01:00;02',1800]]) {
      const count = await js('window.smpteCommits.length');
      await js(`document.querySelector('${selector}').focus()`);
      await call('Input.insertText',{text:label});
      await js(`document.querySelector('${selector}').blur()`);
      await until(`window.smpteCommits.length===${count+1}`);
      assert.equal(await js('window.smpteCommits.at(-1)'),frame);
      await until(`document.querySelector('${selector}').value===${JSON.stringify(label)}`);
    }
    await js(`document.querySelector('${selector}').focus()`);
    await call('Input.insertText',{text:'00:01:00;00'});
    await js(`document.querySelector('${selector}').blur()`);
    await until('!!document.querySelector("[data-testid=cue-err]")');
    assert.deepEqual(await js('window.smpteCommits'),[107892,1800]);
  },1280,720,`(${convertMock})(false,"smpte")`));


test('dirty native close focuses Save & Quit and cancel keeps the session open', () =>
  withBrowser(async ({js,until}) => {
    await until('document.querySelector("[data-testid=toolbar-save]").title.includes("fixture.showproj")');
    await js('window.requestNativeQuit()');
    await until('!!document.querySelector("[data-testid=save-quit]")');
    assert.equal(await js('document.activeElement.dataset.testid'), 'save-quit');
    await js('document.querySelector("[data-testid=cancel-quit]").click()');
    await until('!document.querySelector("[data-testid=save-quit]")');
    assert.deepEqual(await js('window.quitOrder'), []);
    await js('window.requestNativeQuit()');
    await until('!!document.querySelector("[data-testid=save-quit]")');
    await js('document.querySelector("[data-testid=save-quit]").click()');
    await until('window.quitOrder.includes("quit")');
    assert.deepEqual(await js('window.quitOrder'), ['quit']);
  },1280,720,`(${convertMock})(false,"quit-dirty")`));

test('Save & Quit on an untitled project waits for a destination', () =>
  withBrowser(async ({js,until}) => {
    await until('!!document.querySelector("[data-testid=toolbar-save]")');
    await js('window.requestNativeQuit()');
    await until('!!document.querySelector("[data-testid=save-quit]")');
    await js('window.cancelQuitSave = true; document.querySelector("[data-testid=save-quit]").click()');
    await until('!document.querySelector("[data-testid=save-quit]").disabled');
    assert.deepEqual(await js('window.quitOrder'), []);
    await js('window.cancelQuitSave = false; document.querySelector("[data-testid=save-quit]").click()');
    await until('window.quitOrder.includes("quit")');
    assert.equal(await js('window.savedQuitPath'), '/fixtures/copy.showproj');
  },1280,720,`(${convertMock})(false,"quit-untitled")`));

test('startup offers an eligible autosave and restores it on request', () =>
  withBrowser(async ({js,until}) => {
    await until('!!document.querySelector("#recovery-title")');
    assert.equal(await js('!!window.recoveryInvoked'), false);
    assert.equal(await js('document.activeElement.textContent'), 'Khôi phục');
    await js('document.activeElement.click()');
    await until('window.recoveryInvoked === true && !document.querySelector("#recovery-title")');
  },1280,720,`(${convertMock})(false,"startup-recovery")`));

test('File checks for autosave on demand without delaying song selection', () =>
  withBrowser(async ({js,until,wait}) => {
    await until('window.recoveryChecks > 0 && !!document.querySelector("[data-testid=folder-b]")');
    const startupChecks = await js('window.recoveryChecks');
    await wait(1600); // More than two intervals of the former 700 ms recovery poll.
    assert.equal(await js('window.recoveryChecks'), startupChecks, 'closed menu must not poll recovery');

    await js(`window.holdRecoveryCheck = true;
      Array.from(document.querySelectorAll('button.mtop')).find(el => el.textContent === 'File').click();`);
    await until('typeof window.finishRecoveryCheck === "function"');
    await js('document.querySelector("[data-testid=folder-name-a]").click()');
    await until('!!document.querySelector("[data-testid=folder-viewing-a]")');
    assert.equal(await js('document.querySelector("[data-testid=folder-playing-a]").textContent.includes("Đang phát")'), true);
    await wait(800);
    assert.equal(await js('window.recoveryChecks'), startupChecks + 1, 'a slow check must not accumulate requests');
    await js('window.finishRecoveryCheck(true)');
    await until('!!document.querySelector("[data-testid=proj-recover]")?.getClientRects().length');
    await js('window.holdRecoveryCheck = false; document.querySelector("[data-testid=proj-recover]").click()');
    await until('window.recoveryInvoked === true');
  },1280,720,`(${convertMock})(false,"song-status")`));

for (const choice of ['wait', 'cancel', 'native']) {
  test(`U06 ${choice} waits for batch staging cleanup before Quit`, () =>
    withBrowser(async ({js,call,until,wait}) => {
      await until('document.querySelector("[data-testid=toolbar-save]").title.includes("fixture.showproj")');
      await js('document.querySelector(".mtop.tool").click()');
      await js('document.querySelector("[data-testid=tool-menu] button:nth-of-type(3)").click()');
      await until('!!document.querySelector(".docimg-drop")');
      await js('document.querySelector(".docimg-drop").click()');
      await until('!document.querySelector(".docimg-primary").disabled');
      await js('document.querySelector(".docimg-primary").click()');
      await until('window.quitOrder.includes("stage")');
      if (choice === 'native') {
        await js('window.requestNativeQuit()');
      } else {
        await call('Input.dispatchKeyEvent',{type:'keyDown',key:'q',code:'KeyQ',modifiers:4,windowsVirtualKeyCode:81});
        await call('Input.dispatchKeyEvent',{type:'keyUp',key:'q',code:'KeyQ',modifiers:4,windowsVirtualKeyCode:81});
      }
      await wait(100);
      assert.deepEqual(await js('window.quitOrder'),['stage']);
      const button = `[data-testid=docimg-quit-${choice === 'native' ? 'wait' : choice}]`;
      await until(`!!document.querySelector('${button}')`);
      await js(`document.querySelector('${button}').click()`);
      if (choice === 'cancel') await until('window.quitOrder.includes("cancel")');
      assert.equal(await js('window.quitOrder.includes("quit")'),false);
      await js('window.finishDocument()');
      await until('window.quitOrder.includes("quit")');
      assert.deepEqual(await js('window.quitOrder'),choice === 'cancel'
        ? ['stage','cancel','cleanup','quit'] : ['stage','cleanup','quit']);
    },1280,720,`(${convertMock})(false,"document")`));
}


test('Wave 6 opening a project warns once and can show its SMPTE anchors', () =>
  withBrowser(async ({js,until}) => {
    await js('Array.from(document.querySelectorAll(".mtop")).find(e=>e.textContent==="File").click()');
    await js('document.querySelector("[data-testid=proj-open]").click()');
    await until('document.querySelector("[data-testid=proj-msg]").textContent.includes("anchored.showproj")');
    assert.match(await js('document.querySelector("[data-testid=smpte-anchor-notice]")?.textContent ?? ""'), /1.*SMPTE/);
    await js('document.querySelector("[data-testid=smpte-anchor-open]").click()');
    assert.match(await js('document.querySelector("[data-testid=smpte-anchor-list]")?.textContent ?? ""'),
      /Bài thử.*V1.*Cue thử.*00:00:12;04.*\/clip/s);
    assert.equal(await js('!!document.querySelector("[data-testid=smpte-anchor-notice]")'),false);
  },1280,720,`(${convertMock})(false,"anchor-audit")`));


for (const [scenario,frame] of [['audio',87],['paste-single',135]]) {
  test(`Wave 6 paste uses the destination playhead (${scenario})`, () =>
    withBrowser(async ({js,call,until}) => {
      await until(scenario === 'audio'
        ? 'document.querySelector("[data-testid=who]").textContent.includes("Đang phát: A")'
        : 'document.querySelector(".tb2.play").classList.contains("on")');
      await call('Input.dispatchKeyEvent',{type:'keyDown',key:'v',code:'KeyV',modifiers:4,windowsVirtualKeyCode:86});
      await call('Input.dispatchKeyEvent',{type:'keyUp',key:'v',code:'KeyV',modifiers:4,windowsVirtualKeyCode:86});
      await until('typeof window.pasteFrame==="number"');
      assert.equal(await js('window.pasteFrame'),frame);
    },1280,720,`(${convertMock})(false,${JSON.stringify(scenario)})`));
}


test('Wave 6 retains two physical presses one frame apart', () =>
  withBrowser(async ({js,until}) => {
    await until('document.querySelector(".tlhud").textContent.includes("2 lần")');
    await js('document.querySelector("[data-testid=dedupe-cues]")?.click()');
    assert.deepEqual(await js('window.pressFrames'),[10,11]);
    assert.equal(await js('!!document.querySelector("[data-testid=dedupe-cues]")'),false);
  },1280,720,`(${convertMock})(false,"rapid-presses")`));


test('B18 Convert drops an OGG preference saved by an older app', () =>
  withBrowser(async browser => {
    await openConvert(browser);
    await browser.until(enabled('cv-convert'));
    assert.equal(await browser.js('document.querySelector("[data-testid=cv-format]").value'), 'wav');
    assert.equal(await browser.js('!!document.querySelector("[data-testid=cv-format] option[value=ogg]")'),false);
  },1280,720,`(${convertMock})(false,"stale-ogg")`));


test('Wave 6 Save As shows byte and file progress and can cancel', () =>
  withBrowser(async ({js,until}) => {
    await js('Array.from(document.querySelectorAll(".mtop")).find(e=>e.textContent==="File").click()');
    await js('document.querySelector("[data-testid=proj-saveas]").click()');
    await until('Object.hasOwn(window,"saveRequest")');
    assert.match(await js('document.querySelector("[data-testid=save-as-progress]")?.textContent ?? ""'), /1.*2.*12.*20/);
    await js('document.querySelector("[data-testid=save-as-cancel]").click()');
    await until('typeof window.cancelledSave==="string" && window.cancelledSave===window.saveRequest');
    await until('!document.querySelector("[data-testid=save-as-progress]")');
  },1280,720,`(${convertMock})(false,"save-as")`));

test('Mini keeps non-playing timeline still, plays viewed song after stop, and highlights icons without labels', () => {
  const miniMock = () => {
    let activeFolder = 'a';
    let playingSong = 'a';
    let state = 'playing';
    let frame = 120;
    const playheads = { a: 120, b: 0, c: 30 };
    let revision = 1;
    const handlers = new Map();
    const listeners = new Map();
    let nextId = 1;
    setInterval(() => {
      if (state === 'playing' && playingSong) {
        frame += 1;
        playheads[playingSong] = frame;
      }
    }, 30);
    const pad = (n) => String(n).padStart(2, '0');
    const tc = (f) => {
      const s = Math.floor(f / 30);
      return `${pad(Math.floor(s / 3600))}:${pad(Math.floor(s / 60) % 60)}:${pad(s % 60)}:${pad(f % 30)}`;
    };
    const folders = [
      { id: 'a', name: 'Bài A', cue_count: 1, tracks: [{ id: 'v1', name: 'V1', kind: 'video', locked: false }], children: ['ca'] },
      { id: 'b', name: 'Bài B', cue_count: 1, tracks: [{ id: 'v1', name: 'V1', kind: 'video', locked: false }], children: ['cb'] },
      { id: 'c', name: 'Bài C', cue_count: 1, tracks: [{ id: 'v1', name: 'V1', kind: 'video', locked: false }], children: ['cc'] },
    ];
    const cues = [
      { id: 'ca', name: 'Cue A', mode: 'trigger', osc_address: '/a', args: [], enabled: true, duration_frames: 30, color: '#4aa3e0', folder_id: 'a' },
      { id: 'cb', name: 'Cue B', mode: 'trigger', osc_address: '/b', args: [], enabled: true, duration_frames: 30, color: '#ff963a', folder_id: 'b' },
      { id: 'cc', name: 'Cue C', mode: 'trigger', osc_address: '/c', args: [], enabled: true, duration_frames: 30, color: '#3fbf6a', folder_id: 'c' },
    ];
    const instances = [
      { id: 'ia', folder_id: 'a', cue_id: 'ca', start_frame: 300, duration_frames: 60, track: 'v1', args: [], mode: 'trigger', enabled: true, protocol: 'osc' },
      { id: 'ib', folder_id: 'b', cue_id: 'cb', start_frame: 240, duration_frames: 60, track: 'v1', args: [], mode: 'trigger', enabled: true, protocol: 'osc' },
      { id: 'ic', folder_id: 'c', cue_id: 'cc', start_frame: 180, duration_frames: 60, track: 'v1', args: [], mode: 'trigger', enabled: true, protocol: 'osc' },
    ];
    window.miniMockState = () => ({ activeFolder, playingSong, state, frame });
    window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener(_, id) { listeners.delete(id); } };
    window.__TAURI_INTERNALS__ = {
      metadata: { currentWindow: { label: 'mini' }, currentWebview: { label: 'mini' } },
      transformCallback(cb) { const id = nextId++; handlers.set(id, cb); return id; },
      async invoke(command, args = {}) {
        switch (command) {
          case 'plugin:event|listen': { const id = nextId++; listeners.set(id, args); return id; }
          case 'full_snapshot':
            return {
              frame, state, epoch: 1, timecode: tc(frame), rate: '30',
              forwarded: 0, dropped_safe: 0, held: 0, transport_mode: 'safe',
              cues, instances, clips: [], folders,
              active_folder: activeFolder, playing_song: playingSong,
              playhead: playingSong === activeFolder ? frame : (playheads[activeFolder] ?? 0),
              osc_outputs: [], midi_lanes: [], midi_captures: [], midi_armed: [], midi_recording: false,
            };
          case 'transport':
            return {
              frame, state, epoch: 1, timecode: tc(frame), rate: '30',
              forwarded: 0, dropped_safe: 0, held: 0, transport_mode: 'safe',
              playing_song: playingSong,
              playhead: playingSong === activeFolder ? frame : (playheads[activeFolder] ?? 0),
              revision,
            };
          case 'cues':
            return {
              revision, media_revision: 0, cues, instances, clips: [], folders,
              active_folder: activeFolder, playing_song: playingSong,
              playhead: playingSong === activeFolder ? frame : (playheads[activeFolder] ?? 0),
            };
          case 'ltc_status':
            return { running: false, chase: false, frames: 0, rejected: 0, live: false, peak: 0, chase_state: 'off' };
          case 'select_folder':
            activeFolder = args.id;
            revision += 1;
            return;
          case 'audio_start':
            return true;
          case 'transport_play':
            if (playingSong !== activeFolder) {
              playingSong = activeFolder;
              frame = playheads[activeFolder] ?? 0;
            }
            state = 'playing';
            return;
          case 'transport_pause':
            if (state === 'playing' && playingSong) {
              playheads[playingSong] = frame;
              state = 'paused';
            }
            return;
          case 'transport_stop':
            if (playingSong) playheads[playingSong] = 0;
            frame = 0;
            playingSong = null;
            state = 'stopped';
            return;
          case 'transport_seek':
            if (playingSong && playingSong !== activeFolder) {
              playheads[activeFolder] = args.frame;
            } else {
              playheads[activeFolder] = args.frame;
              frame = args.frame;
            }
            return;
          case 'transport_nudge': {
            const delta = Math.round((args.seconds ?? 0) * 30);
            const cur = playingSong === activeFolder ? frame : (playheads[activeFolder] ?? 0);
            const nextF = Math.max(0, cur + delta);
            playheads[activeFolder] = nextF;
            if (!playingSong || playingSong === activeFolder) frame = nextF;
            return;
          }
          case 'get_master_db': return 0;
          case 'available_rates': return [{ num: 30, den: 1, label: '30', drop_frame_capable: false }];
          case 'project_status': return { package: null, dirty: false, revision: '1', name: 'Test', cue_count: 3, media_count: 0, rate: '30', drop_frame: false };
          case 'recovery_available': return false;
          case 'can_undo': return { undo: false, redo: false, depth: 0 };
          case 'resolume_map': return { clips: [] };
          case 'audio_devices':
          case 'ltc_devices':
          case 'midi_ports':
          case 'library': return [];
          case 'midi_learn_status': return null;
          case 'osc_status': return { state: 'off' };
          case 'midi_status': return { active: false, recording: false, ports: [], armed: [], received: 0, ignored: 0, open_controls: 0 };
          default: return {};
        }
      },
    };
  };
  return withBrowser(async ({ js, call, until, wait }) => {
    await call('Page.navigate', { url: 'http://127.0.0.1:5193/mini.html' });
    await until('!!document.querySelector("[data-testid=mini-song-a]")');

    // Initially A is both playing and selected: icon-only badges, no "PHÁT"/"XEM" text.
    await until('document.querySelector("[data-testid=mini-song-a]").classList.contains("playing")');
    assert.equal(await js('document.querySelector("[data-testid=mini-song-a]").classList.contains("sel")'), true);
    assert.equal(await js('!!document.querySelector("[data-testid=mini-song-playing-a]")'), true);
    assert.equal(await js('!!document.querySelector("[data-testid=mini-song-viewing-a]")'), true);
    assert.equal(await js('document.querySelector("[data-testid=mini-song-a]").textContent.trim()'), '▶Bài A');

    // Bug 1: Select B while A is playing -> B's timeline must stay still, A stays green playing, B becomes amber selected.
    await js('document.querySelector("[data-testid=mini-song-b]").click()');
    await until('document.querySelector("[data-testid=mini-song-b]").classList.contains("sel")');
    assert.equal(await js('document.querySelector("[data-testid=mini-song-a]").classList.contains("playing")'), true);
    assert.equal(await js('document.querySelector("[data-testid=mini-song-a]").classList.contains("sel")'), false);
    assert.equal(await js('document.querySelector("[data-testid=mini-song-b]").classList.contains("playing")'), false);
    assert.equal(await js('!!document.querySelector("[data-testid=mini-song-playing-a]")'), true);
    assert.equal(await js('!!document.querySelector("[data-testid=mini-song-viewing-b]")'), true);
    assert.equal(await js('!!document.querySelector("[data-testid=mini-song-viewing-c]")'), false);

    // The "ĐANG PHÁT" tag must not widen the left clock: its border stays sized
    // by the timecode, so the two side clocks hug their counters.
    const tagGeom = await js(`(() => {
      const card = document.querySelector('.m2-card.now');
      const big = card.querySelector('.big').getBoundingClientRect();
      const tag = card.querySelector('.m2-now-tag')?.getBoundingClientRect();
      return {
        gap: tag ? tag.top - big.bottom : null,
        growth: card.getBoundingClientRect().width - big.width,
      };
    })()`);
    assert.ok(tagGeom.gap !== null, 'playing tag should be rendered when another song plays');
    assert.ok(tagGeom.gap >= -1, `tag must sit on its own line under the counter, gap ${tagGeom.gap}`);
    assert.ok(tagGeom.growth <= 26, `left border must hug the counter, grew ${tagGeom.growth}px`);

    const ph1 = await js('document.querySelector("[data-testid=mini-playhead]").style.left');
    const viewTc1 = await js('document.querySelector("[data-testid=mini-view-tc]").textContent');
    const liveTc1 = await js('document.querySelector("[data-testid=mini-tc]").textContent');
    await wait(240);
    const ph2 = await js('document.querySelector("[data-testid=mini-playhead]").style.left');
    const viewTc2 = await js('document.querySelector("[data-testid=mini-view-tc]").textContent');
    const liveTc2 = await js('document.querySelector("[data-testid=mini-tc]").textContent');
    assert.equal(viewTc1, '00:00:00:00');
    assert.equal(viewTc2, '00:00:00:00');
    assert.equal(ph2, ph1, 'viewed playhead of non-playing song must stand still');
    assert.notEqual(liveTc2, liveTc1, 'background playing song clock keeps advancing');

    // Bug 2: Stop A, switch to C in Mini, press Play -> must play C, not A!
    await js('document.querySelector("[data-testid=mini-stop]").click()');
    await until('!document.querySelector("[data-testid=mini-song-a]").classList.contains("playing")');
    await js('document.querySelector("[data-testid=mini-song-c]").click()');
    await until('document.querySelector("[data-testid=mini-song-c]").classList.contains("sel")');
    await js('document.querySelector("[data-testid=mini-play]").click()');
    await until('document.querySelector("[data-testid=mini-song-c]").classList.contains("playing")');
    assert.deepEqual(await js('(() => { const s = window.miniMockState(); return [s.activeFolder, s.playingSong, s.state]; })()'), ['c', 'c', 'playing']);
    const cView1 = await js('document.querySelector("[data-testid=mini-view-tc]").textContent');
    await wait(180);
    const cView2 = await js('document.querySelector("[data-testid=mini-view-tc]").textContent');
    assert.notEqual(cView2, cView1, 'timeline must advance on newly played song C');

    // Pause -> C gets paused icon & class
    await js('document.querySelector("[data-testid=mini-pause]").click()');
    await until('document.querySelector("[data-testid=mini-song-c]").classList.contains("paused")');
    assert.equal(await js('!!document.querySelector("[data-testid=mini-song-paused-c]")'), true);
    assert.equal(await js('!!document.querySelector("[data-testid=mini-song-viewing-c]")'), true);

    // Row 1 clock cards: outer cards tight, middle card wider, no leading minus on next-cue ETA, 1-line name
    const nextEta = await js('document.querySelector("[data-testid=mini-next-eta]").textContent');
    assert.equal(nextEta.startsWith('−') || nextEta.startsWith('-'), false, 'no minus prefix on next cue countdown');
    const cardWidths = await js(`(() => {
      const [a, b, c] = ['.m2-card.now', '.m2-card.next', '.m2-card.rem'].map(s => document.querySelector(s).getBoundingClientRect().width);
      return { now: a, next: b, rem: c, wrap: getComputedStyle(document.querySelector('[data-testid=mini-next-name]')).whiteSpace };
    })()`);
    assert.equal(cardWidths.next > cardWidths.now && cardWidths.next > cardWidths.rem, true);
    assert.equal(cardWidths.wrap, 'nowrap');

    // Nudge buttons (+1s, -0.5s) in timeline header
    await js('document.querySelector("[data-testid=mini-seek-reset]")?.click()');
    await js('document.querySelector("[data-testid=mini-home]").click()');
    await until('document.querySelector("[data-testid=mini-view-tc]").textContent === "00:00:00:00"');
    assert.deepEqual(await js(`Array.from(document.querySelectorAll('.m2-nudge button'), b => b.textContent)`),
      ['−1', '−0.6', '−0.4', '−0.2', '+0.2', '+0.4', '+0.6', '+1']);
    await js('document.querySelector("[data-testid=mini-nudge-plus-1]").click()');
    await until('document.querySelector("[data-testid=mini-view-tc]").textContent === "00:00:01:00"');
    await js('document.querySelector("[data-testid=mini-nudge-minus-0-6]").click()');
    await until('document.querySelector("[data-testid=mini-view-tc]").textContent === "00:00:00:12"');

    // Click on ruler track jumps playhead to target position
    const rt = await js('(() => { const r = document.querySelector("[data-testid=mini-ruler-track]").getBoundingClientRect(); return { x: r.left + r.width * 0.5, y: r.top + r.height * 0.5 }; })()');
    await call('Input.dispatchMouseEvent', { type: 'mousePressed', x: rt.x, y: rt.y, button: 'left', clickCount: 1 });
    await call('Input.dispatchMouseEvent', { type: 'mouseReleased', x: rt.x, y: rt.y, button: 'left', clickCount: 1 });
    await until('document.querySelector("[data-testid=mini-view-tc]").textContent !== "00:00:00:12"');
    const afterRuler = await js('window.miniMockState().frame');
    assert.equal(afterRuler > 400 && afterRuler < 500, true, `expected ~450 frames at mid-ruler, got ${afterRuler}`);

    // Hover over playhead line shows ew-resize cursor and dragging scrubs playhead horizontally
    const phBox = await js('(() => { const r = document.querySelector("[data-testid=mini-playhead]").getBoundingClientRect(); return { x: r.left + 1, y: r.top + r.height * 0.5, x2: r.left + 90 }; })()');
    await call('Input.dispatchMouseEvent', { type: 'mouseMoved', x: phBox.x, y: phBox.y });
    await until('document.querySelector("[data-testid=mini-board]").classList.contains("ph-hover")');
    assert.equal(await js('getComputedStyle(document.querySelector("[data-testid=mini-board]")).cursor'), 'ew-resize');
    await call('Input.dispatchMouseEvent', { type: 'mousePressed', x: phBox.x, y: phBox.y, button: 'left', clickCount: 1 });
    await call('Input.dispatchMouseEvent', { type: 'mouseMoved', x: phBox.x2, y: phBox.y, buttons: 1 });
    await call('Input.dispatchMouseEvent', { type: 'mouseReleased', x: phBox.x2, y: phBox.y, button: 'left', clickCount: 1 });
    await wait(60);
    const afterDrag = await js('window.miniMockState().frame');
    assert.equal(afterDrag > afterRuler + 30, true, `expected playhead drag right from ${afterRuler} to >${afterRuler + 30}, got ${afterDrag}`);
  }, 1000, 620, `(${miniMock})()`);
});

test('split tool targets cue and audio at pointer, scissors still trim', () =>
  withBrowser(async ({js,until,call}) => {
    await until('document.querySelector(".tlhud")?.dataset.audio === "1"');
    const press = async (frame, lane) => {
      const pt = await js(`(() => {
        const hud = document.querySelector('.tlhud').dataset;
        const r = document.querySelector('[data-testid=timeline-canvas]').getBoundingClientRect();
        return {x:r.left+74+(${frame}-Number(hud.scroll))*Number(hud.zoom), y:r.top+36+${lane}*Number(hud.rowh)};
      })()`);
      await call('Input.dispatchMouseEvent', {type:'mouseMoved', ...pt});
      for (const type of ['mousePressed','mouseReleased']) {
        await call('Input.dispatchMouseEvent', {type, ...pt, button:'left', clickCount:1});
      }
    };
    await js('document.querySelector("[data-testid=tool-split]").click()');
    await press(22,0);
    await press(63,1);
    await js('document.querySelector("[data-testid=tool-cut]").click()');
    await press(22,0);
    await until('window.edits.length === 3');
    const edits = await js('window.edits');
    assert.deepEqual(edits.map(([cmd,args]) => [cmd,args.id]), [
      ['split_block','env-block'], ['split_block','audio-main'], ['cut_after','env-block'],
    ]);
    assert.ok(Math.abs(edits[0][1].frame-22)<=1 && Math.abs(edits[1][1].frame-63)<=1);
  }, 1280, 800, `(() => {
    (${convertMock})(false, "envelope");
    window.edits = [];
    const invoke = window.__TAURI_INTERNALS__.invoke;
    window.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
      if (cmd === 'split_block' || cmd === 'cut_after') {
        window.edits.push([cmd,args]);
        return 'split-1';
      }
      const result = await invoke(cmd,args);
      if (cmd === 'full_snapshot' || cmd === 'cues') {
        if (result.folders) result.folders[0].tracks.push({id:'a1',name:'A1',kind:'audio'});
        result.clips = [{id:'audio-main', folder_id:'main', media_id:'song', track:'a1',
          start_frame:30, duration_frames:90, source_in_secs:0, name:'Nhạc thử'}];
      }
      return result;
    };
  })()`));

test('music inspector edits start and gain on the selected clip', () =>
  withBrowser(async ({js,until,call}) => {
    await until('document.querySelector(".tlhud")?.dataset.audio === "1"');
    const pt = await js(`(() => {
      const r = document.querySelector('[data-testid=timeline-canvas]').getBoundingClientRect();
      const hud = document.querySelector('.tlhud').dataset;
      return {x:r.left+74+48*Number(hud.zoom),y:r.top+40};
    })()`);
    for (const type of ['mousePressed','mouseReleased']) {
      await call('Input.dispatchMouseEvent', {type,...pt,button:'left',clickCount:1});
    }
    await until('!!document.querySelector("[data-testid=audio-start]")');
    const enter = async (id,text,key='Enter') => {
      await js(`document.querySelector('[data-testid=${id}]').focus()`);
      await call('Input.insertText',{text});
      for (const type of ['keyDown','keyUp']) await call('Input.dispatchKeyEvent',{type,key,code:key});
    };
    await enter('audio-start','00:00:03:05');
    await until('document.querySelector("[data-testid=audio-start]").value === "00:00:03:05"');
    await enter('audio-start','00:00:04:30');
    await until('!!document.querySelector(".cueinsp-err")');
    await enter('audio-start','00:00:08:00','Escape');
    await enter('audio-gain','-4,5');
    await until('document.querySelector("[data-testid=audio-gain-slider]").value === "-4.5"');
    await js('document.querySelector("[data-testid=audio-gain-reset]").click()');
    await until('document.querySelector("[data-testid=audio-gain-slider]").value === "0"');
    const pos = await js(`(() => {
      const r = document.querySelector('[data-testid=audio-gain-slider]').getBoundingClientRect();
      return {x:r.left+r.width/2,y:r.top+r.height/2};
    })()`);
    for (const type of ['mousePressed','mouseReleased']) {
      await call('Input.dispatchMouseEvent', {type,...pos,button:'left',clickCount:1});
    }
    await until('window.musicWrites.length >= 4');
    const edits = await js('window.musicWrites');
    assert.deepEqual(edits.slice(0,3),[
      {id:'music',field:'start_frame',value:95},
      {id:'music',field:'gain_db',value:-4.5},
      {id:'music',field:'gain_db',value:0},
    ]);
    assert.ok(Math.abs(edits[3].value+24)<1);
    assert.equal(edits.length,4);
  },1280,800,`(() => {
    (${convertMock})(false, "envelope");
    window.musicWrites = [];
    const clip = {id:'music',folder_id:'main',media_id:'song',track:'a1',
      start_frame:30,duration_frames:90,source_in_secs:0,name:'Track',gain_db:0};
    const invoke = window.__TAURI_INTERNALS__.invoke;
    window.__TAURI_INTERNALS__.invoke = async (cmd,args) => {
      if (cmd === 'set_audio_field') {
        window.musicWrites.push(args);
        clip[args.field] = args.value;
        return;
      }
      const result = await invoke(cmd,args);
      if (cmd === 'full_snapshot' || cmd === 'cues') {
        if (result.folders) result.folders[0].tracks = [{id:'a1',name:'A1',kind:'audio'}];
        result.instances = [];
        result.clips = [{...clip}];
      }
      return result;
    };
  })()`));

test('Float presets allow editing independently without writing until Apply', () =>
  withBrowser(async ({js,call,until}) => {
    const mouse = (type,x,y,buttons) => call('Input.dispatchMouseEvent',{
      type,x,y,buttons,button:type==='mouseMoved'?'none':'left',clickCount:1
    });
    await until('document.querySelector(".tlhud span")?.textContent.startsWith("1 lần")');
    const pos = await js(`(()=>{
      const r=document.querySelector('[data-testid=timeline-canvas]').getBoundingClientRect();
      return [r.left+74+22*Number(document.querySelector('.tlhud').dataset.zoom),r.top+36];
    })()`);
    await mouse('mousePressed',...pos,1);
    await mouse('mouseReleased',...pos,0);
    await until('!!document.querySelector(".envhead button")');
    await js('document.querySelector(".envhead button").click()');
    await until('!!document.querySelector("dialog .envlevels")');
    const select = i=>js('document.querySelectorAll(".envlevels button")['+i+'].click()');
    const first = ()=>js(`(()=>{
      const r=document.querySelector('.envsvg circle').getBoundingClientRect();
      return [r.left+r.width/2,r.top+r.height/2];
    })()`);
    const [,start]=await first();
    for(const i of [1,2,3]) {
      await select(i);
      const [x,y]=await first();
      assert.ok(Math.abs(y-start)<1);
      await mouse('mousePressed',x,y,1);
      await mouse('mouseMoved',x,y-i*20,1);
      await mouse('mouseReleased',x,y-i*20,0);
      await until('!document.querySelector(".envapply").disabled');
      assert.ok(Math.abs((await first())[1]-start+i*20)<2);
      assert.equal(await js('document.querySelector(".envvalue input").disabled'),false);
    }
    await select(1);
    assert.ok(Math.abs((await first())[1]-start+20)<2);
    await js('document.querySelector(".envcommit button").click()');
    assert.ok(Math.abs((await first())[1]-start)<1);
    assert.deepEqual(await js('window.envelopeCommits'),[]);
  },1280,840,`(${convertMock})(false,"envelope-direct")`));
