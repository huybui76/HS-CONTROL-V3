 remote â no fire button, no
    // tap-to-run. They display name / countdown / time only. Transport runs from
    // the PLAY/PAUSE/STOP row and the folder timeline.
    // color sweep bar (fills as the countdown approaches the cue)
    var bar=document.createElement('div'); bar.className='cue-bar';
    var fillb=document.createElement('div'); fillb.className='cue-bar-fill';
    fillb.style.background=c.color||'#3dffa0';
    bar.appendChild(fillb); row.appendChild(bar);
    row.appendChild(sw); row.appendChild(n); row.appendChild(cdn); row.appendChild(at);
    cueBox.appendChild(row);
   });
   div.appendChild(cueBox);
   list.appendChild(div);
  });
 }
 // --- 60fps render loop (no network needed between polls) -------------------
 var tcEl=$('tc'), nx=$('nx'), nxn=$('nxn'), rm=$('rm'), rmf=$('rmf');
 function loop(){
  var f=est();
  var ltc=clockSrc==='ltc';
  var absF=Math.max(0,Math.floor(f+((ltc&&clockOff!=null)?clockOff:(app.off||0))));
  if(ltc&&clockDrop&&Math.round(fps)===30){
   // 29.97 drop-frame: ;00 / ;01 do not exist at minutes not divisible by 10
   var ff=absF%30; if(ff<2&&Math.floor(absF/30)%60===0&&Math.floor(absF/1800)%10!==0)absF-=ff+1;
  }
  var tcs=fmt(absF);
  if(ltc&&clockDrop)tcs=tcs.replace(/:(\d\d)$/,';$1');   // 29.97 drop-frame
  tcEl.textContent=tcs;
  var playing=(ltc&&clockFolder)?clockFolder:app.playing;
  var fid=(running&&playing)?playing:app.active;
  document.body.classList.toggle('ltcmode',ltc);
  var lb=$('ltc');
  if(lb){var lt=running?'LTC':tx('ltcLost');if(lb.textContent!==lt)lb.textContent=lt;lb.classList.toggle('lost',!running)}
  var fo=null,i;
  var fs=app.folders||[];
  for(i=0;i<fs.length;i++){if(fs[i].id===fid){fo=fs[i];break}}
  var clips=fo?(fo.clips||[]):[];
  if(view==='tl')drawTl(f,fo,running);
  var up=null;
  clips.forEach(function(c){if(c.start>f&&(!up||c.start<up.start))up=c});
  nx.textContent=up?('-'+fmt(up.start-f)):'--:--:--:--';
  nxn.textContent=up?up.name:tx('noUpcomingCue');
  var end=0; clips.forEach(function(c){end=Math.max(end,c.start+c.dur)});
  rm.textContent=fmt(Math.max(0,end-f));
  rmf.textContent=fo?fo.name:'\u00a0';
  $('bplay').classList.toggle('lit',running);
  $('bpause').classList.toggle('lit',!running&&app.mode==='paused');
  $('bstop').classList.toggle('lit',!running&&app.mode!=='paused');
  var nodes=document.querySelectorAll('.folder');
  for(i=0;i<nodes.length;i++){
   var el=nodes[i], id=el.dataset.fid;
   el.classList.toggle('playing',id===playing);
   el.classList.toggle('selected',id===app.active&&id!==playing);
   var tag=el.querySelector('.tag');
   if(tag){
    var st=id===playing?'play':(id===app.active?'sel':'');
    var t=st==='play'?tx('playing'):(st==='sel'?tx('selected'):tx('tapToSelect'));
    if(tag.textContent!==t){tag.textContent=t;tag.className='tag'+(st?' '+st:'')}
   }
  }
  var tls=document.querySelectorAll('.tl');
  for(i=0;i<tls.length;i++){
   var tl=tls[i], ph=tl.querySelector('.ph');
   var len=parseFloat(tl.dataset.len)||1;
   var show=tl.dataset.fid===fid;
   ph.style.display=show?'block':'none';
   if(show)ph.style.left=Math.min(100,f/len*100)+'%';
  }
  // YC4: per-cue countdown + color sweep. For the active/playing folder, each
  // cue counts down to its trigger; the bar fills (in the cue's own colour) over
  // a look-ahead window, then the cue flashes as it passes.
  var fpsR=Math.max(1,Math.round(fps));
  var rows=document.querySelectorAll('.cue');
  // each row is ONE placed clip and carries its own start+end. The colour bar
  // sweeps the FULL length of that clip on the timeline (start -> end), for both
  // the control remote and the /review page. Overlapping / duplicate clips each
  // sweep independently.
  for(i=0;i<rows.length;i++){
   var row=rows[i];
   var cdn=row.querySelector('.cdn');
   var fillb=row.querySelector('.cue-bar-fill');
   var startStr=row.dataset.start;
   var isThis=row.dataset.fid===fid;
   if(!isThis||startStr===''||startStr==null){
    row.style.display='';
    if(cdn)cdn.textContent='';
    if(fillb)fillb.style.width='0%';
    row.classList.remove('imminent','passed');
    continue;
   }
   var start=parseFloat(startStr);
   var durv=parseFloat(row.dataset.dur)||0;
   var endStr=row.dataset.end;
   var endF=(endStr!==''&&endStr!=null)?parseFloat(endStr):(start+(durv>0?durv:fpsR*4));
   if(endF<=start)endF=start+(durv>0?durv:fpsR*4);
   var rem=start-f; // frames until the cue starts
   if(rem>0){
    // before the cue: show the countdown, bar empty (row visible)
    row.style.display='';
    if(cdn)cdn.textContent='-'+fmt(rem);
    if(fillb)fillb.style.width='0%';
    row.classList.toggle('imminent',running&&rem<=fpsR*10);
    row.classList.remove('passed');
   }else if(f<endF){
    // INSIDE the cue: colour sweeps full start -> end; show elapsed time in-cue
    row.style.display='';
    var prog=Math.max(0,Math.min(1,(f-start)/(endF-start)));
    if(fillb)fillb.style.width=(prog*100)+'%';
    if(cdn)cdn.textContent=running?fmt(f-start):'';
    row.classList.toggle('passed',running);
    row.classList.remove('imminent');
   }else{
    // past the cue's end: once its colour has run FULL, the cue disappears from
    // the folder while playing; it comes back as soon as playback stops or the
    // playhead is moved back before/into it.
    if(running){ row.style.display='none'; }
    else {
     row.style.display='';
     if(fillb)fillb.style.width='100%';
     if(cdn)cdn.textContent='';
     row.classList.remove('imminent','passed');
    }
   }
  }
  requestAnimationFrame(loop);
 }
 // --- TIMELINE view ------------------------------------------------------------
 // The running folder drawn like the app: lanes (Vâ¦ / Aâ¦ / Râ¦), cue clips with
 // their names (no slot numbers, no notes), songs with their waveform and the
 // red bar. While it runs the red bar stays at 30 % and the lanes scroll under
 // it; stopped, a drag pans and a tap jumps there (not in review / LTC).
 var view='list';
 try{view=localStorage.getItem('404tc.remote.view')==='tl'?'tl':'list'}catch(e){}
 var ZOOMS=[5,10,20,40,80,160,320], zi=2;
 try{var zz=parseInt(localStorage.getItem('404tc.remote.zoom'),10);if(zz>=0&&zz<ZOOMS.length)zi=zz}catch(e){}
 var pan=null, panAt=0, drag=null;
 function setView(v){
  view=v;document.body.classList.toggle('tlview',v==='tl');
  $('vlist').classList.toggle('on',v!=='tl');$('vtl').classList.toggle('on',v==='tl');
  try{localStorage.setItem('404tc.remote.view',v)}catch(e){}
 }
 function setZoom(i){zi=Math.max(0,Math.min(ZOOMS.length-1,i));try{localStorage.setItem('404tc.remote.zoom',String(zi))}catch(e){}}
 function hexAmp(h,i){var c=h.charCodeAt(i);return ((c<=57?c-48:c-87)&15)/15}
 function rr(ctx,x,y,w,h,r){r=Math.min(r,w/2,h/2);ctx.beginPath();ctx.moveTo(x+r,y);ctx.lineTo(x+w-r,y);ctx.quadraticCurveTo(x+w,y,x+w,y+r);ctx.lineTo(x+w,y+h-r);ctx.quadraticCurveTo(x+w,y+h,x+w-r,y+h);ctx.lineTo(x+r,y+h);ctx.quadraticCurveTo(x,y+h,x,y+h-r);ctx.lineTo(x,y+r);ctx.quadraticCurveTo(x,y,x+r,y);ctx.closePath()}
 function hms(fr){fr=Math.max(0,Math.round(fr));var fp=Math.max(1,Math.round(fps));var t=Math.floor(fr/fp);return pad(t/3600)+':'+pad(Math.floor(t/60)%60)+':'+pad(t%60)}
 var tlGeom=null;
 function drawTl(f,fo,isRun){
  var cv=$('tlc');if(!cv)return;
  var dpr=window.devicePixelRatio||1, W=Math.round(cv.clientWidth*dpr), H=Math.round(cv.clientHeight*dpr);
  if(W<10||H<10)return;
  if(cv.width!==W)cv.width=W;if(cv.height!==H)cv.height=H;
  var ctx=cv.getContext('2d');ctx.clearRect(0,0,W,H);
  var nm=$('tlvname');var nmt=fo?fo.name:'';if(nm.textContent!==nmt)nm.textContent=nmt;
  var zl=$('zl');var zt=ZOOMS[zi]+'s';if(zl.textContent!==zt)zl.textContent=zt;
  if(!fo){tlGeom=null;return}
  var fp=Math.max(1,Math.round(fps));
  var lanes=(fo.lanes&&fo.lanes.length)?fo.lanes:[{n:'V1',k:'v'},{n:'A1',k:'a'}];
  var LW=Math.round(44*dpr), RH=Math.round(20*dpr);
  var lh=Math.max(26*dpr,Math.min(90*dpr,(H-RH)/lanes.length));
  var vis=ZOOMS[zi]*fp, ppf=(W-LW)/vis;
  // follow the red bar while running (unless the user just panned)
  var now=performance.now();
  if(pan==null||(isRun&&now-panAt>4000&&!drag))pan=null;
  var v0=pan!=null?pan:(f-vis*0.3);
  tlGeom={LW:LW,ppf:ppf,v0:v0,dpr:dpr,fid:fo.id,vis:vis};
  var X=function(fr){return LW+(fr-v0)*ppf};
  // lanes
  for(var li=0;li<lanes.length;li++){
   var y=RH+li*lh;
   ctx.fillStyle=li%2?'rgba(255,255,255,.025)':'rgba(255,255,255,.045)';ctx.fillRect(LW,y,W-LW,lh);
   ctx.fillStyle='rgba(255,255,255,.06)';ctx.fillRect(LW,y+lh-1,W-LW,1);
  }
  // ruler
  var steps=[1,2,5,10,15,30,60,120,300,600],st=steps[steps.length-1];
  for(var si=0;si<steps.length;si++){if(steps[si]*fp*ppf>=70*dpr){st=steps[si];break}}
  ctx.fillStyle='#101218';ctx.fillRect(LW,0,W-LW,RH);
  ctx.font='600 '+(10*dpr)+'px Montserrat,system-ui,sans-serif';ctx.textBaseline='middle';
  var s0=Math.floor(Math.max(0,v0)/(st*fp))*st;
  for(var sec=s0;sec*fp<v0+vis+st*fp;sec+=st){
   var x=X(sec*fp);if(x<LW-1)continue;
   ctx.fillStyle='rgba(255,255,255,.18)';ctx.fillRect(Math.round(x),RH-6*dpr,1,6*dpr);
   ctx.fillStyle='rgba(255,255,255,.07)';ctx.fillRect(Math.round(x),RH,1,H-RH);
   ctx.fillStyle='#8a8ea3';ctx.fillText(hms(sec*fp),x+3*dpr,RH/2);
  }
  // clips
  var clips=fo.clips||[];
  var fs=Math.max(9*dpr,Math.min(16*dpr,lh*0.32));
  for(var ci=0;ci<clips.length;ci++){
   var c=clips[ci];var ln=(c.ln!=null&&c.ln>=0)?c.ln:(c.music?lanes.length-1:0);
   if(ln>=lanes.length)continue;
   var x0=X(c.start),x1=X(c.start+Math.max(1,c.dur));
   if(x1<LW||x0>W)continue;
   var y0=RH+ln*lh+3*dpr,h=lh-6*dpr,col=c.color||'#3dffa0';
   var inside=f>=c.start&&f<c.start+c.dur;
   ctx.save();ctx.beginPath();ctx.rect(LW,0,W-LW,H);ctx.clip();
   rr(ctx,x0,y0,Math.max(2*dpr,x1-x0),h,5*dpr);
   if(c.music){
    ctx.fillStyle='rgba(255,255,255,.06)';ctx.fill();
    ctx.strokeStyle='rgba(255,255,255,.18)';ctx.lineWidth=dpr;ctx.stroke();
    var wp=c.wp||c.pk;
    if(wp&&wp.length){
     ctx.fillStyle=col;var mid=y0+h/2,amp=h*0.44;
     var a=Math.max(LW,x0),b=Math.min(W,x1),stp=Math.max(1,Math.round(dpr));
     var ad=c.ad>0?c.ad:(c.dur/fp),ao=c.ao||0;
     for(var px=a;px<b;px+=stp){
      var t=ao+((px-x0)/ppf)/fp;var k=Math.floor(t/ad*wp.length);
      if(k<0||k>=wp.length)continue;var v=Math.max(0.04,hexAmp(wp,k))*amp;
      ctx.fillRect(px,mid-v,stp,v*2);
     }
    }
   }else{
    ctx.globalAlpha=inside?1:0.86;ctx.fillStyle=col;ctx.fill();ctx.globalAlpha=1;
    if(inside){ctx.strokeStyle='#fff';ctx.lineWidth=2*dpr;ctx.stroke()}
   }
   // the name sticks to the left edge while the clip scrolls off
   if(x1-x0>14*dpr&&c.name){
    ctx.beginPath();ctx.rect(Math.max(x0,LW),y0,Math.min(x1,W)-Math.max(x0,LW),h);ctx.clip();
    ctx.font='800 '+Math.round(fs)+'px Montserrat,system-ui,sans-serif';
    ctx.fillStyle=c.music?'#f4f5fb':'rgba(8,10,14,.92)';ctx.textBaseline='middle';
    ctx.fillText(c.name,Math.max(x0,LW)+6*dpr,c.music?y0+fs*0.8:y0+h/2);
   }
   ctx.restore();
  }
  // the red bar
  var px0=X(f);
  if(px0>=LW&&px0<=W){
   ctx.fillStyle='#ff3b3b';ctx.fillRect(Math.round(px0-dpr),0,Math.max(2,Math.round(2*dpr)),H);
   ctx.beginPath();ctx.moveTo(px0-6*dpr,0);ctx.lineTo(px0+6*dpr,0);ctx.lineTo(px0,8*dpr);ctx.closePath();ctx.fill();
  }
  // lane labels (opaque column: clips scroll UNDER it)
  ctx.fillStyle='#0b0c10';ctx.fillRect(0,0,LW,H);
  ctx.fillStyle='rgba(255,255,255,.1)';ctx.fillRect(LW-1,0,1,H);
  ctx.font='800 '+Math.round(11*dpr)+'px Montserrat,system-ui,sans-serif';ctx.textBaseline='middle';
  for(li=0;li<lanes.length;li++){
   var L=lanes[li];ctx.fillStyle=L.k==='a'?'#46f0b0':L.k==='r'?'#ff7b7b':'#ff5a5a';
   ctx.fillText(L.n,10*dpr,RH+li*lh+lh/2);
  }
 }
 (function(){
  var cv=$('tlc');if(!cv)return;
  cv.addEventListener('pointerdown',function(e){
   if(!tlGeom)return;cv.setPointerCapture(e.pointerId);
   drag={x:e.clientX,v0:tlGeom.v0,moved:false};
  });
  cv.addEventListener('pointermove',function(e){
   if(!drag||!tlGeom)return;var dx=(e.clientX-drag.x)*tlGeom.dpr;
   if(Math.abs(dx)>6*tlGeom.dpr)drag.moved=true;
   if(drag.moved){pan=drag.v0-dx/tlGeom.ppf;panAt=performance.now()}
  });
  function up(e){
   if(!drag)return;var d=drag;drag=null;
   if(d.moved||!tlGeom)return;
   if(IS_REVIEW||clockSrc==='ltc')return;
   var r=cv.getBoundingClientRect();var x=(e.clientX-r.left)*tlGeom.dpr;
   if(x<tlGeom.LW)return;
   var fr=Math.max(0,Math.round(tlGeom.v0+(x-tlGeom.LW)/tlGeom.ppf));
   pan=null;cmd('jump:'+tlGeom.fid+':'+fr);
  }
  cv.addEventListener('pointerup',up);cv.addEventListener('pointercancel',function(){drag=null});
  tap($('zin'),function(){setZoom(zi-1)});
  tap($('zout'),function(){setZoom(zi+1)});
  tap($('vlist'),function(){setView('list')});
  tap($('vtl'),function(){setView('tl')});
  setView(view);
 })();
 // --- poll the desktop app ---------------------------------------------------
 function setConn(on){var d=$('dot');if(!d)return;if(on)d.classList.add('on');else d.classList.remove('on')}
 // the page only loads if the server is up â show the green dot immediately
 setConn(true);
 // NTP-style clock sync. /clock is a tiny JSON served straight from the Rust
 // clock thread (no JS on the desktop involved), polled 5x/s:
 //   â¢ one-way network latency is compensated with rtt/2,
 //   â¢ each low-latency sample SLEWS the local anchor (never jumps it),
 // so the remote timecode is accurate to a few milliseconds and glides
 // perfectly smoothly even over jittery Wi-Fi. A jump only happens when the
 // transport really seeked (error > half a second).
 var haveSync=false;
 function clockPoll(){
  var t0=performance.now();
  fetch('/clock',{cache:'no-store'}).then(function(r){return r.json()}).then(function(c){
   var t1=performance.now(), rtt=t1-t0;
   var nFps=c.fps||30, nRun=!!c.running;
   clockSrc=c.src||'clock'; clockOff=(typeof c.off==='number')?c.off:null; clockFolder=c.folder||null; clockDrop=!!c.drop;
   var sample=(c.frame||0)+(nRun?(rtt/2)/1000*nFps:0);
   if(!haveSync||nRun!==running||nFps!==fps||!nRun){
    // first sample / transport state changed / stopped: take it directly
    anchorF=sample; anchorT=t1; running=nRun; fps=nFps; haveSync=true;
   }else{
    var err=sample-est();
    if(Math.abs(err)>fps*0.5){
     anchorF=sample; anchorT=t1;            // real seek â accept the jump
    }else if(rtt<300){
     anchorF=est()+err*0.18; anchorT=t1;    // glide toward the good sample
    }else{
     anchorF=est(); anchorT=t1;             // laggy sample â just re-anchor
    }
   }
   setConn(true);
   setTimeout(clockPoll,200);
  }).catch(function(){setConn(false);haveSync=false;setTimeout(clockPoll,800)});
 }
 // app structure (folders / cues / waveforms / mode) â heavier, 2x/s is plenty
 function statePoll(){
  fetch('/state',{cache:'no-store'}).then(function(r){return r.json()}).then(function(j){
   var a=j.app||{};
   // (2.5.6) the app runs as the DEMO
   $('demo').style.display=j.demo?'':'none';
   // accent color follows the app's Interface Color
   if(a.accent){document.documentElement.style.setProperty('--ac',a.accent)}
   if(a.accentRgb){document.documentElement.style.setProperty('--acr',a.accentRgb)}
   var relang=applyTexts(a.i18n,a.lang);
   // (3.0.1) a folder's playhead ("ph") moves on every frame while it runs â
   // this page never draws it (the red bar / colour sweep ride the clock):
   // left out, so the list is rebuilt only when the list itself changed.
   // (Rebuilt every ~0.5 s while playing, the running cue's colour sweep
   // restarted from 0 each time â it flickered on the phone / iPad.)
   var k=JSON.stringify(a.folders||[],function(n,v){return n==='ph'?undefined:v})+'|'+a.fps+'|'+a.off+'|'+(a.playing||'');
   if(k!==appKey||relang){appKey=k;app=a;renderList()}else{app=a}
   setTimeout(statePoll,500);
  }).catch(function(){setTimeout(statePoll,1200)});
 }
 tap($('bplay'),function(){cmd('play')});
 tap($('bpause'),function(){cmd('pause')});
 tap($('bstop'),function(){cmd('stop')});
 clockPoll();
 statePoll();
 requestAnimationFrame(loop);
})();
</script>
</body></html>text/html; charset=utf-8font/woff2<body><body class="review">{"folders":[]}{"clock":,"app":{"tc