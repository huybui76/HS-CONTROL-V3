// Envelope editor: the 0–1 curve of a recorded fader.
//
// A fader is a continuous control, so a block that only remembers two values loses
// everything the operator did in between. This draws the block as a curve and lets
// the curve be edited: click to add a point, drag to adjust it, or
// double-click to remove it.
//
// Values are stored as thousandths (integers) because they have to survive an
// `Eq`-comparing scheduler action and a JSON round-trip unchanged; the UI converts
// only when drawing.
//
// The gesture is committed **once**, on pointer-up: writing through on every
// pointermove would flood the undo-coalescing path with a full document write per
// pixel, and a drag would become dozens of IPC round trips.
import { useId, useLayoutEffect, useEffect, useMemo, useRef, useState } from 'react';
import type { EnvPointDto } from './api';
import { simplifyEnvelope, editEnvelope, envelopeCurve, moveEnvelopePoint, normaliseEnvelope, trackEnvelopeDrag } from './envelope';
import Modal from './Modal';

interface Props {
  /** Breakpoints, `at` in frames from the block start, `value_milli` 0..1000. */
  points: EnvPointDto[];
  original?: EnvPointDto[];
  onApply: (points: EnvPointDto[] | null, expected: EnvPointDto[], edited: boolean) => Promise<boolean>;
  /** The block's length, so the curve can be drawn against its real window. */
  durationFrames: number;
  /** Frames per second, for the axis label. */
  fps: number;
  title: string;
  readOnly?: boolean;
  /** Called on release, with the whole new point list. */
  onChange: (points: EnvPointDto[]) => void;
}

const levels = ['Original', 'Fine 1%', 'Normal 3%', 'Strong 5%'];
const tolerances = [0,10,30,50];

function curvePath(points: EnvPointDto[], end: number, x: (at:number)=>number, y:(v:number)=>number) {
  const graph = envelopeCurve(points,end);
  if (!graph) return '';
  const xy = (p: EnvPointDto) => `${x(p.at)},${y(p.value_milli)}`;
  return `M${x(0)},${y(graph.first.value_milli)} L${xy(graph.first)} ` +
    graph.segments.map(({control1,control2,end}) => `C${xy(control1)} ${xy(control2)} ${xy(end)}`).join(' ') +
    ` L${x(end)},${y((graph.segments.at(-1)?.end ?? graph.first).value_milli)}`;
}

export default function EnvelopeEditor(props: Props) {
  const [expanded, setExpanded] = useState(false);
  const [level,setLevel] = useState<number|null>(null);
  const [windowRange,setRange] = useState([0,1]);
  const [busy,setBusy] = useState(false);
  const source = props.original ?? props.points;
  // Keep independent edits while comparing presets. The project stays untouched
  // until Apply, including for recorded cues which aren't in the undo stack.
  const [edits,setEdits] = useState<Record<number, EnvPointDto[]>>({});
  const [baseline,setBaseline] = useState<EnvPointDto[] | null>(null);
  const choose = (i:number) => {
    if (i === 0 && !props.original && !Object.keys(edits).length) {
      setLevel(null);
      setBaseline(null);
      return;
    }
    setBaseline(previous => previous ?? props.points);
    setLevel(i);
  };
  const cancel = () => {
    setLevel(null);
    setBaseline(null);
    setEdits({});
  };
  const preset = useMemo(() => level === null ? null : simplifyEnvelope(source,tolerances[level]),[source,level]);
  const edited = level !== null && !!edits[level];
  const preview = level === null ? null : edits[level] ?? preset;
  const restore = level === 0 && !edited && !!props.original;
  const apply = async () => {
    if (busy || !preview || !baseline || props.readOnly) return;
    setBusy(true);
    try { if (await props.onApply(restore ? null : preview, baseline, edited)) cancel(); }
    finally { setBusy(false); }
  };
  const graph = <EnvelopeGraph key={level ?? 'live'} {...props} expanded={expanded} points={preview ?? props.points}
    readOnly={props.readOnly || busy}
    onChange={next => {
      if (level === null) props.onChange(next);
      else setEdits(previous => ({...previous, [level]:next}));
    }}
    previewing={level !== null} windowRange={windowRange} setRange={setRange}
    actions={<>
      <button disabled={!props.original || busy || props.readOnly} onClick={()=>{ setEdits(({0:_, ...others})=>others); choose(0); }}
        title="Xem trước bản gốc, sau đó nhấn Áp dụng để khôi phục">↶ Khôi phục bản gốc</button>
      <div className="envcommit">
        <button disabled={busy || level === null} onClick={cancel}>Hủy</button>
        <button className="envapply" disabled={busy || props.readOnly || !preview ||
          !preview.length || (!edited && !restore && preview.length === source.length)}
          onClick={apply}>{restore ? 'Áp dụng bản gốc' : 'Áp dụng'}</button>
      </div>
    </>} />;
  const panel = <>
    <div className="envhead">
      <strong>ĐƯỜNG CONG FLOAT</strong><b title={props.title}>{props.title}</b>
      <button type="button" data-modal-focus data-testid="envelope-expand"
         onClick={() => setExpanded(!expanded)}>{expanded ? 'Đóng' : '⤢  Mở biểu đồ lớn'}</button>
    </div>
    <div className="envtools">
      <strong>SIMPLIFY</strong>
      <div className="envlevels">{levels.map((label,i)=>
        <button key={label} aria-pressed={level===i || (level===null && !props.original && !i)}
          disabled={busy || source.length<3 || props.readOnly}
          onClick={()=>choose(i)}>{label}{edits[i] ? ' •' : ''}</button>)}</div>
      <span aria-live="polite">{source.length} → {(preview ?? props.points).length} điểm
        <b> {source.length ? Math.round(((preview ?? props.points).length/source.length-1)*100) : 0}%</b>
      </span>
    </div>
    {graph}
  </>;
  return <div className="envwrap">{expanded ?
    <Modal className="modal-backdrop" aria-label={`Đường cong Float · ${props.title}`}
      onDismiss={()=>setExpanded(false)}>
      <section className="modal envmodal">{panel}</section>
    </Modal> : panel}</div>;
}

function EnvelopeGraph({ points, durationFrames, fps, onChange, expanded, readOnly, previewing,
  windowRange, setRange, actions }: Props & { expanded:boolean; previewing:boolean;
  windowRange:number[]; setRange:(range:number[])=>void; actions:React.ReactNode }) {
  const svg = useRef<SVGSVGElement>(null);
  const [W,setWidth] = useState(600);
  const clipId = useId().replace(/:/g,"");
  useLayoutEffect(()=>{
    setWidth(svg.current!.clientWidth);
    const observer = new ResizeObserver(([entry])=>setWidth(Math.max(100,entry.contentRect.width)));
    observer.observe(svg.current!);
    return ()=>observer.disconnect();
  },[]);
  const H = expanded ? 320 : 154;
  const PAD = 16;
  const left = 37, width = W-left-PAD;
  const [from,to] = windowRange;
  const lastFrame = Math.max(0,durationFrames-1);
  const span = Math.max(1,lastFrame)*(to-from);
  const start = lastFrame*from;
  const scale = {
    x:(frame:number)=>left+(frame-start)*width/span,
    y:(v:number)=>H-PAD-v*(H-2*PAD)/1000,
    at:(x:number)=>Math.min(lastFrame,Math.round(start+Math.max(0,Math.min(1,(x-left)/width))*span)),
    milli:(y:number)=>Math.round((H-PAD-y)*1000/(H-2*PAD)),
  };
  const minRange = Math.min(1, 5/Math.max(1,lastFrame));
  const zoom = (factor:number, center=(from+to)/2) => {
    const size = Math.max(minRange,Math.min(1,(to-from)*factor));
    const low = Math.max(0,Math.min(1-size,center-size/2));
    setRange([low,low+size]);
  };
  const navDrag = useRef<{start:number; mode:string; low:number; high:number} | null>(null);
  const [drag, setDrag] = useState<number | null>(null);
  const [selectedAt, setSelectedAt] = useState<number | null>(null);
  const dragCleanup = useRef<(() => void) | null>(null);
  useEffect(() => () => dragCleanup.current?.(), []);
  const sliderDraft = useRef<EnvPointDto[] | null>(null);
  /** The curve as it looks mid-drag; `null` means "whatever the document says". */
  const [draft, setDraft] = useState<EnvPointDto[] | null>(null);
  /** Same list as `draft`, readable from event handlers without a stale closure. */
  const draftRef = useRef<EnvPointDto[] | null>(null);
  const clickedKeyframe = useRef<'press' | 'drag' | null>(null);


  // A block with no envelope is drawn as an empty grid, not as an error.
  const shown = useMemo(
    () => normaliseEnvelope(draft ?? points),
    [draft, points],
  );

  const pointer = (e: { currentTarget: SVGElement; clientX: number; clientY: number }) => {
    const r = e.currentTarget.getBoundingClientRect();
    // The SVG is stretched to the panel, so map client pixels back onto the
    // viewBox: without this a click lands at the wrong frame on a wide panel.
    const sx = r.width > 0 ? W / r.width : 1;
    const sy = r.height > 0 ? H / r.height : 1;
    return { px: (e.clientX - r.left) * sx, py: (e.clientY - r.top) * sy };
  };

  const setBoth = (next: EnvPointDto[] | null) => {
    draftRef.current = next;
    setDraft(next);
  };

  const visible = shown.filter(p=>p.at >= start && p.at<=start+span);
  const dense = visible.length > width/10;
  const locked = readOnly;
  const selected = shown.findIndex(p => p.at === selectedAt && p.at <= lastFrame);
  const current = shown[drag ?? selected];
  const path = curvePath(shown,lastFrame,scale.x,scale.y);
  const navPath = curvePath(shown,lastFrame,f=>1000*f/Math.max(1,lastFrame),v=>28-v*.026);
  const ticks = W>550 ? 6 : 3;
  const editSelected = (milli: number) => editEnvelope(shown, selected, shown[selected].at, milli);

  return (
    <>
      <svg ref={svg}
        width="100%"
        height={H}
        viewBox={`0 0 ${W} ${H}`}
        preserveAspectRatio="none"
        className={expanded ? "envsvg envsvg-large" : "envsvg"}
        data-testid="envelope-editor"
        onPointerDown={() => { clickedKeyframe.current = null; }}
        onClick={(e) => {
          if (clickedKeyframe.current) {
            if (clickedKeyframe.current === 'press' && e.detail === 2 && !locked && selected >= 0) {
              if (previewing && shown.length === 1) return;
              setSelectedAt(null);
              onChange(shown.filter((_, i) => i !== selected));
            }
            clickedKeyframe.current = null;
            return;
          }
          if (locked) return;
          const { px, py } = pointer(e);
          if (px<left || px>W-PAD) return;
          if (dense) { zoom(.5,scale.at(px)/Math.max(1,lastFrame)); return; }
          const at = scale.at(px);
          const existing = shown.findIndex(point => point.at === at);
          onChange(editEnvelope(shown, existing >= 0 ? existing : null, at, scale.milli(py)));
          setSelectedAt(at);
        }}
      >
        {[0,25,50,75,100].map(t=><g key={t}>
          <line x1={left} y1={scale.y(t*10)} x2={W-PAD} y2={scale.y(t*10)} stroke="#29363e"/>
          <text x={left-6} y={scale.y(t*10)+3} textAnchor="end">{t}%</text>
        </g>)}
        {Array.from({length:ticks+1},(_,i)=>{
          const x=left+i*width/ticks;
          return <g key={i}>
            <line x1={x} y1={PAD} x2={x} y2={H-PAD} stroke="#213039"/>
            <text x={x} y={H-3} textAnchor={!i?'start':i===ticks?'end':'middle'}>
              {((from+(to-from)*i/ticks)*durationFrames/Math.max(1,fps)).toFixed(2)}s
            </text>
          </g>;
        })}
        <defs><clipPath id={clipId}><rect x={left-6} y={0} width={width+12} height={H}/></clipPath></defs>
        <g clipPath={`url(#${clipId})`}>
        {path && (
          <>
            <path d={`${path} V${H - PAD} H${scale.x(0)} Z`} fill="#73e0bf" fillOpacity=".18" />
            <path d={path} fill="none" stroke="#91efd0" strokeWidth="1.6"
                  vectorEffect="non-scaling-stroke" strokeLinejoin="round" />
          </>
        )}
        {shown.map((p, i) => (!dense || drag===i) && p.at >= start && p.at <= start+span && (
          <circle
            key={`${p.at}-${i}`}
            cx={scale.x(p.at)}
            cy={scale.y(p.value_milli)}
            r={drag === i || selected === i ? 4.5 : 2.8}
            fill={drag === i || selected === i ? '#dcfcef' : '#28554b'}
            stroke="#c7f8e6"
            strokeWidth="1.5"
            vectorEffect="non-scaling-stroke"
            style={{ cursor: locked ? 'default' : 'grab' }}
            onPointerDown={(e) => {
              if (e.button !== 0 || locked) return;
              e.stopPropagation();
              const rect = e.currentTarget.ownerSVGElement!.getBoundingClientRect();
              const { pointerId, clientX, clientY } = e;
              clickedKeyframe.current = 'press';
              setSelectedAt(p.at);
              setDrag(i);

              dragCleanup.current?.();
              dragCleanup.current = trackEnvelopeDrag(pointerId, event => {
                const dx = event.clientX - clientX, dy = event.clientY - clientY;
                if (!dx && !dy && clickedKeyframe.current !== 'drag') return;
                clickedKeyframe.current = 'drag';
                const at = p.at + dx / rect.width * W / width * span;
                const milli = p.value_milli - dy / rect.height * H / (H - PAD * 2) * 1000;
                setBoth(moveEnvelopePoint(shown, i, at, milli, lastFrame));
              }, commit => {
                dragCleanup.current = null;
                const next = draftRef.current;
                setDrag(null);
                setBoth(null);
                if (commit && next) {
                  setSelectedAt(next[i].at);
                  if (next[i].at !== p.at || next[i].value_milli !== p.value_milli) onChange(next);
                }
              });
            }}
          />
        ))}
        </g>
      </svg>
      <div className="envnav" title="Kéo vùng chọn để di chuyển, kéo hai mép để phóng to"
        onPointerDown={e=>{
          if (e.button!==0) return;
          const r=e.currentTarget.getBoundingClientRect();
          const x=(e.clientX-r.left)/r.width;
          const mode=(e.target as HTMLElement).dataset.edge ?? 'move';
          const low=mode==='move' && (x<from || x>to) ? Math.max(0,Math.min(1-(to-from),x-(to-from)/2)) : from;
          const high=low+(to-from);
          navDrag.current={start:x,mode,low,high};
          e.currentTarget.setPointerCapture(e.pointerId);
          setRange([low,high]);
        }}
        onPointerMove={e=>{
          const d=navDrag.current;
          if(!d)return;
          const r=e.currentTarget.getBoundingClientRect();
          const dx=(e.clientX-r.left)/r.width-d.start;
          const shift=Math.max(-d.low,Math.min(1-d.high,dx));
          if(d.mode==='left')setRange([Math.max(0,Math.min(d.high-minRange,d.low+dx)),d.high]);
          else if(d.mode==='right')setRange([d.low,Math.min(1,Math.max(d.low+minRange,d.high+dx))]);
          else setRange([d.low+shift,d.high+shift]);
        }}
        onLostPointerCapture={()=>{navDrag.current=null;}}>
        <svg width="100%" height="100%" viewBox="0 0 1000 30" preserveAspectRatio="none">
          <path d={navPath} fill="none" stroke="#78cbb2" vectorEffect="non-scaling-stroke"/>
        </svg>
        <div style={{left:from*100+'%',width:(to-from)*100+'%'}}>
          <i data-edge="left">Ⅱ</i><i data-edge="right">Ⅱ</i>
        </div>
      </div>
      <div className="envfoot">
        {actions}
        <div className="envzoom">
          <button aria-label="Thu nhỏ" disabled={to-from>=1} onClick={()=>zoom(2)}>−</button>
          <button title="Xem toàn bộ" onClick={()=>setRange([0,1])}>{+((1/(to-from)).toFixed(1))}×</button>
          <button aria-label="Phóng to" disabled={to-from<=minRange} onClick={()=>zoom(.5)}>+</button>
        </div>
      </div>
      <div className="envhint">{readOnly ? 'Làn đang khóa' : previewing ?
        'Chỉnh thử · Áp dụng lưu mức đang chọn · Hủy bỏ mọi chỉnh thử' : dense ?
        'Phóng to để chỉnh từng điểm' : 'Bấm để thêm điểm · kéo để chỉnh · nhấp đúp để xóa'}</div>
      {shown.length === 0 && (
        <div className="envempty">Chưa có keyframe</div>
      )}
      {!dense && <div className="envvalue">
        <span>{current ? `${(current.at / Math.max(1, fps)).toFixed(2)} s` : 'Chọn keyframe'}</span>
        <input aria-label="Giá trị keyframe" type="range" min={0} max={1000}
               value={current?.value_milli ?? 0} disabled={!current || readOnly || drag !== null}
               onPointerDown={() => { sliderDraft.current = shown; }}
               onChange={e => {
                 const next = editSelected(Number(e.currentTarget.value));
                 if (sliderDraft.current) setBoth(next);
                 else onChange(next);
               }}
               onPointerUp={() => {
                 if (sliderDraft.current && draftRef.current) onChange(draftRef.current);
                 sliderDraft.current = null;
                 setBoth(null);
               }}
               onPointerCancel={() => { sliderDraft.current = null; setBoth(null); }}
        />
        <output>{current ? (current.value_milli / 1000).toFixed(3) : '—'}</output>
      </div>}
    </>
  );
}
