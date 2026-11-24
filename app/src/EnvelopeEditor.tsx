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
import { useEffect, useMemo, useRef, useState } from 'react';
import type { EnvPointDto } from './api';
import { editEnvelope, envelopeCurve, moveEnvelopePoint, normaliseEnvelope, trackEnvelopeDrag } from './envelope';
import Modal from './Modal';

interface Props {
  /** Breakpoints, `at` in frames from the block start, `value_milli` 0..1000. */
  points: EnvPointDto[];
  /** The block's length, so the curve can be drawn against its real window. */
  durationFrames: number;
  /** Frames per second, for the axis label. */
  fps: number;
  title: string;
  readOnly?: boolean;
  /** Called on release, with the whole new point list. */
  onChange: (points: EnvPointDto[]) => void;
}

const H = 128;
const PAD = 16;
const W = 320;

/** Frames → x, value → y. Kept here so the drag code and the drawing agree. */
function makeScale(duration: number) {
  const span = Math.max(0, duration - 1);
  return {
    x: (at: number) => PAD + (Math.min(span, Math.max(0, at)) / Math.max(1, span)) * (W - PAD * 2),
    y: (milli: number) => H - PAD - (Math.min(1000, Math.max(0, milli)) / 1000) * (H - PAD * 2),
    at: (px: number) =>
      Math.round(Math.min(1, Math.max(0, (px - PAD) / Math.max(1, W - PAD * 2))) * span),
    milli: (py: number) =>
      Math.round(Math.min(1, Math.max(0, (H - PAD - py) / Math.max(1, H - PAD * 2))) * 1000),
  };
}

export default function EnvelopeEditor(props: Props) {
  const [expanded, setExpanded] = useState(false);
  return (
    <div className="envwrap">
      <div className="envhead">
        <span className="cueinsp-lbl">Đường cong Float</span>
        <button type="button" className="cueinsp-ghost" data-testid="envelope-expand"
                onClick={() => setExpanded(true)}>Mở biểu đồ lớn</button>
      </div>
      {!expanded && <EnvelopeGraph {...props} />}
      {expanded && (
        <Modal className="modal-backdrop" aria-label={`Đường cong Float · ${props.title}`}
               onDismiss={() => setExpanded(false)}>
          <section className="modal envmodal">
            <div className="envhead">
              <h3>{props.title} · Float</h3>
              <button type="button" data-modal-focus onClick={() => setExpanded(false)}>Đóng</button>
            </div>
            <EnvelopeGraph {...props} expanded />
          </section>
        </Modal>
      )}
    </div>
  );
}

function EnvelopeGraph({ points, durationFrames, fps, onChange, expanded, readOnly }: Props & { expanded?: boolean }) {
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
  const scale = useMemo(() => makeScale(durationFrames), [durationFrames]);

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

  const lastFrame = Math.max(0, durationFrames - 1);
  const selected = shown.findIndex(p => p.at === selectedAt && p.at <= lastFrame);
  const current = shown[drag ?? selected];
  const graph = envelopeCurve(shown, lastFrame);
  const xy = (p: EnvPointDto) => `${scale.x(p.at)},${scale.y(p.value_milli)}`;
  const path = graph
    ? `M${PAD},${scale.y(graph.first.value_milli)} L${xy(graph.first)} ` +
      graph.segments.map(({ control1, control2, end }) => `C${xy(control1)} ${xy(control2)} ${xy(end)}`).join(' ') +
      ` L${W - PAD},${scale.y((graph.segments.at(-1)?.end ?? graph.first).value_milli)}`
    : '';
  const editSelected = (milli: number) => editEnvelope(shown, selected, shown[selected].at, milli);

  return (
    <>
      <div className="envhint">{readOnly ? 'Làn đang khóa' : 'Bấm để thêm điểm · kéo để chỉnh · nhấp đúp để xóa'}</div>
      <svg
        width="100%"
        height={expanded ? 320 : 138}
        viewBox={`0 0 ${W} ${H}`}
        preserveAspectRatio="none"
        className={expanded ? "envsvg envsvg-large" : "envsvg"}
        data-testid="envelope-editor"
        onPointerDown={() => { clickedKeyframe.current = null; }}
        onClick={(e) => {
          if (clickedKeyframe.current) {
            if (clickedKeyframe.current === 'press' && e.detail === 2 && !readOnly && selected >= 0) {
              setSelectedAt(null);
              onChange(shown.filter((_, i) => i !== selected));
            }
            clickedKeyframe.current = null;
            return;
          }
          if (readOnly) return;
          const { px, py } = pointer(e);
          const at = scale.at(px);
          const existing = shown.findIndex(point => point.at === at);
          onChange(editEnvelope(shown, existing >= 0 ? existing : null, at, scale.milli(py)));
          setSelectedAt(at);
        }}
      >
        <g stroke="#221f28" strokeWidth="1">
          {[0.25, 0.5, 0.75, 1].map((t) => (
            <line key={t} x1={PAD} y1={scale.y(t * 1000)} x2={W - PAD} y2={scale.y(t * 1000)} />
          ))}
          <line x1={PAD} y1={H - PAD} x2={W - PAD} y2={H - PAD} />
        </g>
        {path && (
          <>
            <path d={`${path} V${H - PAD} H${PAD} Z`} fill="#73e0bf" fillOpacity=".18" />
            <path d={path} fill="none" stroke="#91efd0" strokeWidth="1.6"
                  vectorEffect="non-scaling-stroke" strokeLinejoin="round" />
          </>
        )}
        {shown.map((p, i) => p.at <= lastFrame && (
          <circle
            key={`${p.at}-${i}`}
            cx={scale.x(p.at)}
            cy={scale.y(p.value_milli)}
            r={drag === i || selected === i ? 4.7 : 3.3}
            fill={drag === i || selected === i ? '#dcfcef' : '#28554b'}
            stroke="#c7f8e6"
            strokeWidth="1.5"
            vectorEffect="non-scaling-stroke"
            style={{ cursor: readOnly ? 'default' : 'grab' }}
            onPointerDown={(e) => {
              if (e.button !== 0 || readOnly) return;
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
                const at = p.at + dx / rect.width * W / (W - PAD * 2) * lastFrame;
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
        <g fill="#6b7280" fontSize="7.5" fontFamily="ui-monospace">
          <text x={PAD} y={10}>1</text>
          <text x={PAD} y={H - 3}>0</text>
          <text x={W - PAD} y={H - 3} textAnchor="end">
            {(durationFrames / Math.max(1, fps)).toFixed(2)}s
          </text>
        </g>
      </svg>
      {shown.length === 0 && (
        <div className="envempty">Chưa có keyframe</div>
      )}
      <div className="envvalue">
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
      </div>
    </>
  );
}
