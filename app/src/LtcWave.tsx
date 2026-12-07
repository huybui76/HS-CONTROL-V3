import { memo } from 'react';

/** Draw the recent input at its actual amplitude, including before LTC decodes. */
export default memo(function LtcWave({ samples }: { samples?: number[] }) {
  const points = samples && samples.length >= 2
    ? samples.map((sample, index) => {
      const x = index * 160 / (samples.length - 1);
      const y = 16 - 14 * Math.min(1, Math.max(-1, sample));
      return `${x.toFixed(2)},${y.toFixed(2)}`;
    }).join(' ')
    : '';

  return (
    <svg className="ltc-wave-trace" viewBox="0 0 160 32" preserveAspectRatio="none" aria-hidden="true">
      <line x1="0" x2="160" y1="16" y2="16" vectorEffect="non-scaling-stroke" />
      {points && <polyline points={points} fill="none" vectorEffect="non-scaling-stroke" />}
    </svg>
  );
});
