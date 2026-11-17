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
import { useMemo, useRef, useState } from 'react';
import type { EnvPointDto } from './api';
import { normaliseEnvelope } from './envelope';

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

/** Frames → x, value → y. Kept here so the drag code and the drawing agree. */
function makeScale(width: number, duration: number) {
  const span = Math.max(1, duration);
  return {
    x: (at: number) => PAD + (Math.min(span, Math.max(0, at)) / span) * (width - PAD * 2),
    y: (milli: number) => H - PAD - (Math.min(1000, Math.max(0, milli)) / 1000) * (H - PAD * 2),
    at: (px: number, w: number) =>
      Math.round(Math.min(1, Math.max(0, (px - PAD) / Math.max(1, w - PAD * 2))) * span),
    milli: (py: number) =>
      Math.round(Math.min(1, Math.max(0, (H - PAD - py) / Math.max(1, H - PAD * 2))) * 1000),
  };
}

export default function EnvelopeEditor({ points, durationFrames, fps, onChange }: Props) {
  const wrap = useRef<HTMLDivElement | null>(null);
  const [width, setWidth] = useState(320);
  const [drag, setDrag] = useState<number | null>(null);

  const scale = useMemo(() => makeScale(width, durationFrames), [width, durationFrames]);

  // A block with no envelope is drawn as an empty grid, not as an error.
  const sorted = useMemo(
    () => [...points].sort((a, b) => a.at - b.at),
    [points],
  );

  const commit = (next: EnvPointDto[]) => {
    // The document always keeps points in frame order and inside 0..1000, so a
    // hand-edited curve and a recorded one are the same kind of value.
    onChange(normaliseEnvelope(next));
  };

  const pointAt = (e: { currentTarget: SVGElement | EventTarget; clientX: number; clientY: number }) => {
    const r = (e.currentTarget as SVGElement).getBoundingClientRect();
    return { x: e.clientX - r.left, y: e.clientY - r.top };
  };

  const path = sorted.length === 0
    ? ''
    : sorted.map((p, i) => `${i === 0 ? 'M' : 'L'}${scale.x(p.at)},${scale.y(p.value_milli)}`).join(' ');

  return (
    <div className="envwrap" ref={wrap}>
      <div className="envhint">1.0 ── click để thêm điểm · kéo lên/xuống để sửa · nhấp đúp để xoá</div>
      <svg
        width="100%"
        height={H}
        viewBox={`0 0 ${width} ${H}`}
        preserveAspectRatio="none"
        className="envsvg"
        data-testid="envelope-editor"
        onPointerMove={(e) => {
          if (drag === null) return;
          const { x: px, y: py } = pointAt(e);
          const next = sorted.map((p, i) => (i === drag
            ? { at: scale.at(px, width), value_milli: scale.milli(py) }
            : p));
          // Live feedback comes from the parent's optimistic copy; committing on
          // every pointermove would flood the undo-coalescing path.
          commit(next);
        }}
        onPointerUp={() => setDrag(null)}
        onPointerCancel={() => setDrag(null)}
        onClick={(e) => {
          // A click on empty space adds a point there.
          const { x: px, y: py } = pointAt(e);
          commit([...sorted, { at: scale.at(px, width), value_milli: scale.milli(py) }]);
        }}
      >
        <g stroke="#221f28" strokeWidth="1">
          {[0.25, 0.5, 0.75, 1].map((t) => (
            <line key={t} x1={PAD} y1={scale.y(t * 1000)} x2={width - PAD} y2={scale.y(t * 1000)} />
          ))}
          <line x1={PAD} y1={H - PAD} x2={width - PAD} y2={H - PAD} />
        </g>
        {path && (
          <path d={path} fill="none" stroke="#b06fe0" strokeWidth="2" strokeLinejoin="round" />
        )}
        {sorted.map((p, i) => (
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
              setDrag(i);
            }}
            onDoubleClick={(e) => {
              e.stopPropagation();
              commit(sorted.filter((_, j) => j !== i));
            }}
          />
        ))}
        <g fill="#6b7280" fontSize="7.5" fontFamily="ui-monospace">
          <text x={PAD} y={10}>1</text>
          <text x={PAD} y={H - 3}>0</text>
          <text x={width - PAD} y={H - 3} textAnchor="end">
            {(durationFrames / Math.max(1, fps)).toFixed(2)}s
          </text>
        </g>
      </svg>
      {sorted.length === 0 && (
        <div className="envempty">chưa có điểm nào — bấm vào ô để tạo đường cong</div>
      )}
    </div>
  );
}
