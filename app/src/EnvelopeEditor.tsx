// Envelope editor: the 0–1 curve of a recorded fader.
//
// A fader is a continuous control, so a block that only remembers two values loses
// everything the operator did in between. This draws the block as a curve and lets
// the curve be edited: click to add a point, drag one vertically to change its
// value, double-click to remove it.
//
// Values are stored as thousandths (integers) because they have to survive an
// `Eq`-comparing scheduler action and a JSON round-trip unchanged; the UI converts
// only when drawing.
//
// The gesture is committed **once**, on pointer-up: writing through on every
// pointermove would flood the undo-coalescing path with a full document write per
// pixel, and a drag would become dozens of IPC round trips.
import { useMemo, useRef, useState } from 'react';
import type { EnvPointDto } from './api';
import { editEnvelope, normaliseEnvelope } from './envelope';

interface Props {
  /** Breakpoints, `at` in frames from the block start, `value_milli` 0..1000. */
  points: EnvPointDto[];
  /** The block's length, so the curve can be drawn against its real window. */
  durationFrames: number;
  /** Frames per second, for the axis label. */
  fps: number;
  /** Called on release, with the whole new point list. */
  onChange: (points: EnvPointDto[]) => void;
}

const H = 96;
const PAD = 16;
const W = 320;

/** Frames → x, value → y. Kept here so the drag code and the drawing agree. */
function makeScale(duration: number) {
  const span = Math.max(1, duration);
  return {
    x: (at: number) => PAD + (Math.min(span, Math.max(0, at)) / span) * (W - PAD * 2),
    y: (milli: number) => H - PAD - (Math.min(1000, Math.max(0, milli)) / 1000) * (H - PAD * 2),
    at: (px: number) =>
      Math.round(Math.min(1, Math.max(0, (px - PAD) / Math.max(1, W - PAD * 2))) * span),
    milli: (py: number) =>
      Math.round(Math.min(1, Math.max(0, (H - PAD - py) / Math.max(1, H - PAD * 2))) * 1000),
  };
}

export default function EnvelopeEditor({ points, durationFrames, fps, onChange }: Props) {
  const [drag, setDrag] = useState<number | null>(null);
  /** The curve as it looks mid-drag; `null` means "whatever the document says". */
  const [draft, setDraft] = useState<EnvPointDto[] | null>(null);
  /** Same list as `draft`, readable from event handlers without a stale closure. */
  const draftRef = useRef<EnvPointDto[] | null>(null);
  /** A pointer-up that ended a drag must not also count as a click-to-add. */
  const dragged = useRef(false);
  /** The last double-click consumed its two clicks; neither may add a point. */
  const dbl = useRef(false);
  /** The press started on a point, so its click must not add another one. */
  const onPoint = useRef(false);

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

  /** Finish a drag, committing only when the value actually moved. */
  const release = () => {
    const next = draftRef.current;
    setDrag(null);
    setBoth(null);
    if (next) onChange(normaliseEnvelope(next));
  };

  const path = shown.length === 0
    ? ''
    : shown.length === 1
      // One point is a flat line across the block, not an invisible dot.
      ? `M${PAD},${scale.y(shown[0].value_milli)} L${W - PAD},${scale.y(shown[0].value_milli)}`
      : shown.map((p, i) => `${i === 0 ? 'M' : 'L'}${scale.x(p.at)},${scale.y(p.value_milli)}`).join(' ');

  return (
    <div className="envwrap">
      <div className="envhint">1.0 ── click để thêm điểm · kéo lên/xuống để sửa · nhấp đúp để xoá</div>
      <svg
        width="100%"
        height={H}
        viewBox={`0 0 ${W} ${H}`}
        preserveAspectRatio="none"
        className="envsvg"
        data-testid="envelope-editor"
        onPointerMove={(e) => {
          if (drag === null) return;
          const { py } = pointer(e);
          dragged.current = true;
          const base = draftRef.current ?? shown;
          // Vertical only: the point keeps its frame, so a drag never reorders the
          // curve under the operator's hand (nor changes which point is dragged).
          const next = base.map((p, i) => (i === drag ? { ...p, value_milli: scale.milli(py) } : p));
          setBoth(next);
        }}
        onPointerUp={() => { if (drag !== null) release(); }}
        onPointerCancel={() => { setDrag(null); setBoth(null); }}
        onPointerLeave={() => { if (drag !== null) release(); }}
        onClick={(e) => {
          // The click that ends a drag, either click of a double-click, and a click
          // on an existing point are all *not* "add a point" gestures.
          if (dragged.current) { dragged.current = false; return; }
          if (dbl.current) { dbl.current = false; return; }
          if (onPoint.current) { onPoint.current = false; return; }
          const { px, py } = pointer(e);
          onChange(editEnvelope(points, null, scale.at(px), scale.milli(py)));
        }}
      >
        <g stroke="#221f28" strokeWidth="1">
          {[0.25, 0.5, 0.75, 1].map((t) => (
            <line key={t} x1={PAD} y1={scale.y(t * 1000)} x2={W - PAD} y2={scale.y(t * 1000)} />
          ))}
          <line x1={PAD} y1={H - PAD} x2={W - PAD} y2={H - PAD} />
        </g>
        {path && (
          <path d={path} fill="none" stroke="#b06fe0" strokeWidth="2" strokeLinejoin="round" />
        )}
        {shown.map((p, i) => (
          <circle
            key={`${p.at}-${i}`}
            cx={scale.x(p.at)}
            cy={scale.y(p.value_milli)}
            r={drag === i ? 5 : 4}
            fill="#0d1118"
            stroke="#e6d3f7"
            strokeWidth="2"
            style={{ cursor: 'ns-resize' }}
            onPointerDown={(e) => {
              e.stopPropagation();
              dragged.current = false;
              onPoint.current = true;
              setDrag(i);
              setBoth(shown);
            }}
            onDoubleClick={(e) => {
              e.stopPropagation();
              dbl.current = true;
              setDrag(null);
              setBoth(null);
              // Both clicks of the double-click were swallowed by the guard above;
              // the removal itself is this commit.
              onChange(normaliseEnvelope(shown.filter((_, j) => j !== i)));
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
        <div className="envempty">chưa có điểm nào — bấm vào ô để tạo đường cong</div>
      )}
    </div>
  );
}
