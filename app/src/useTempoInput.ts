import { useState, useEffect } from 'react';
import { tempo, type Bin } from './bpm';

// Conventional onset detection only. The file-analysis worker never sees these buffers.
export function useTempoInput(source: string, device: string) {
  const [devices, setDevices] = useState<MediaDeviceInfo[]>([]);
  const [meter, setMeter] = useState({ bins: [] as Bin[], bpm: 0, phase: 0, confidence: 0, error: '' });
  useEffect(() => {
    let disposed = false,
      stream: MediaStream | undefined,
      context: AudioContext | undefined,
      timer = 0;
    setMeter({ bins: [], bpm: 0, phase: 0, confidence: 0, error: '' });
    if (source === 'NHẠC' || source === 'TAP') return;
    const stop = () => {
      clearInterval(timer);
      stream?.getTracks().forEach((t) => t.stop());
      void context?.close();
    };
    async function start() {
      if (!navigator.mediaDevices?.getUserMedia) throw Error('Không truy cập được ngõ vào âm thanh');
      stream = await navigator.mediaDevices.getUserMedia({
        audio: {
          deviceId: device ? { exact: device } : undefined,
          echoCancellation: false,
          autoGainControl: false,
          noiseSuppression: false,
        },
      });
      if (disposed) {
        stop();
        return;
      }
      context = new AudioContext();
      const analyzer = context.createAnalyser();
      analyzer.fftSize = 1024;
      context.createMediaStreamSource(stream).connect(analyzer);
      await context.resume();
      const inputs = await navigator.mediaDevices.enumerateDevices();
      if (disposed) return;
      setDevices(inputs.filter((d) => d.kind === 'audioinput'));
      const buf = new Float32Array(analyzer.fftSize);
      const bins: Bin[] = [];
      let last = -1,
        lastCheck = 0,
        reading = tempo([]);
      const origin = performance.now();
      timer = window.setInterval(() => {
        const now = performance.now(),
          index = Math.floor((now - origin) / 10);
        if (index === last) return;
        analyzer.getFloatTimeDomainData(buf);
        const rms = Math.sqrt(buf.reduce((s, x) => s + x * x, 0) / buf.length);
        if (index - last > 25) bins.length = 0;
        for (let i = Math.max(last + 1, index - 24); i <= index; i++) bins.push([rms, 0]);
        last = index;
        if (bins.length > 800) bins.splice(0, bins.length - 800);
        if (now - lastCheck > 500) {
          const r = tempo(bins);
          reading = { ...r, phase: (origin + (index + 1 - bins.length) * 10) / 1000 + r.phase };
          lastCheck = now;
        }
        if (index % 5 === 0) setMeter({ ...reading, bins: bins.slice(-350), error: '' });
      }, 9);
    }
    void start().catch((e) => {
      stop();
      if (!disposed) setMeter((m) => ({ ...m, error: String(e) }));
    });
    return () => {
      disposed = true;
      stop();
    };
  }, [source, device]);
  return { devices, meter };
}
