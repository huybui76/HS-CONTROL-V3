import { useEffect, useState } from 'react';
import { api, type LtcDevice, type LtcStatus } from './api';
import Modal from './Modal';

export default function LtcPanel({ status, busy, error, onToggle, onClose }: {
  status: LtcStatus | null;
  busy: boolean;
  error: string;
  onToggle: (device?: string) => void;
  onClose: () => void;
}) {
  const [devices, setDevices] = useState<LtcDevice[]>([]);
  const [pick, setPick] = useState('');
  const [loadError, setLoadError] = useState('');
  const following = !!(status?.running && status?.chase);

  useEffect(() => {
    if (!api.isTauri) return;
    let alive = true;
    void Promise.all([api.ltcConfig(), api.ltcDevices()]).then(([config, inputs]) => {
      if (!alive) return;
      setDevices(inputs);
      const choice = status?.device || config.device;
      if (inputs.some((input) => input.name === choice)) setPick(choice);
      else if (inputs.length === 1) setPick(inputs[0].name);
    }).catch((failure) => { if (alive) setLoadError(String(failure)); });
    return () => { alive = false; };
  }, [status?.device]);

  return (
    <Modal className="modal-backdrop" aria-labelledby="ltc-title" onDismiss={onClose}>
      <section className="modal insp ltc-setup-dialog" data-testid="ltc-panel">
        <h3 id="ltc-title">Cài đặt LTC</h3>
        <label htmlFor="ltc-input-device">NGÕ VÀO TIMECODE</label>
        <select id="ltc-input-device" data-testid="ltc-device" data-modal-focus
          value={pick} disabled={following || busy} onChange={(event) => setPick(event.target.value)}>
          <option value="">{devices.length ? 'Chọn thiết bị' : 'Chưa thấy thiết bị đầu vào'}</option>
          {devices.map((device) => (
            <option key={device.name} value={device.name}>
              {device.name} · {device.channels}ch · {device.sample_rate}Hz
            </option>
          ))}
        </select>
        <div className="ltc-tc" data-testid="ltc-timecode">{status?.timecode ?? '--:--:--:--'}</div>
        {(error || loadError) && <p role="alert">{error || loadError}</p>}
        <div className="actions">
          <button type="button" onClick={onClose}>Đóng</button>
          {following
            ? <button type="button" data-testid="ltc-stop" disabled={busy} onClick={() => onToggle()}>Tắt LTC</button>
            : <button type="button" className="primary" data-testid="ltc-start" disabled={busy || !pick}
                onClick={() => onToggle(pick)}>Bật LTC</button>}
        </div>
      </section>
    </Modal>
  );
}
