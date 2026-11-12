import { useEffect, useState } from 'react';
import { api } from './api';

/**
 * Reusable cue lists.
 *
 * A list is a set of cue *definitions* that can be dropped into any song, in any
 * show. It never carries timeline positions, lanes or appearances: loading one
 * adds cues to the sidebar and nothing else, exactly like pressing "+ Cue" that
 * many times.
 */
export default function CueListDrawer({ folderId, folderName, onLoaded, onClose }: {
  folderId: string;
  folderName: string;
  onLoaded: () => void;
  onClose: () => void;
}) {
  const [lists, setLists] = useState<{ name: string; count: number; created_at: string }[]>([]);
  const [name, setName] = useState(folderName);
  const [msg, setMsg] = useState('');
  const [busy, setBusy] = useState(false);

  const refresh = async () => {
    if (!api.isTauri) return;
    try { setLists(await api.cueLists()); } catch (e) { setMsg(String(e)); }
  };
  useEffect(() => { void refresh(); }, []);

  const save = async () => {
    if (!api.isTauri) return;
    if (!name.trim()) { setMsg('nhập tên danh sách'); return; }
    setBusy(true);
    try {
      const n = await api.saveCueList(folderId, name.trim());
      setMsg(`đã lưu ${n} cue vào "${name.trim()}"`);
      await refresh();
    } catch (e) { setMsg(`lưu thất bại: ${e}`); }
    finally { setBusy(false); }
  };

  const load = async (listName: string) => {
    if (!api.isTauri) return;
    setBusy(true);
    try {
      const ids = await api.loadCueList(listName, folderId);
      setMsg(`đã nạp ${ids.length} cue vào ${folderName} (chưa đặt lên timeline)`);
      onLoaded();
    } catch (e) { setMsg(`nạp thất bại: ${e}`); }
    finally { setBusy(false); }
  };

  const remove = async (listName: string) => {
    if (!api.isTauri) return;
    try { await api.deleteCueList(listName); await refresh(); }
    catch (e) { setMsg(`xoá thất bại: ${e}`); }
  };

  return (
    <div className="culist" data-testid="cue-list-drawer">
      <div className="culist-head">
        <b>DANH SÁCH CUE</b>
        <span className="spacer" />
        <button onClick={onClose} data-testid="culist-close">×</button>
      </div>

      <div className="culist-save">
        <input data-testid="culist-name" value={name}
               placeholder="Tên danh sách"
               onChange={(e) => setName(e.target.value)} />
        <button data-testid="culist-save" disabled={busy} onClick={() => void save()}>
          Lưu bài hiện tại…
        </button>
      </div>

      <ul className="culist-items">
        {lists.map((l) => (
          <li key={l.name} data-testid={`culist-${l.name}`}>
            <div className="culist-name">
              <b>{l.name}</b>
              <small>{l.count} cue{l.created_at ? ` · ${l.created_at.slice(0, 10)}` : ''}</small>
            </div>
            <button data-testid={`culist-load-${l.name}`} disabled={busy}
                    onClick={() => void load(l.name)}>Nạp</button>
            <button className="danger" disabled={busy}
                    onClick={() => void remove(l.name)}>🗑</button>
          </li>
        ))}
        {lists.length === 0 && (
          <li className="culist-empty">Chưa có danh sách nào — lưu bài hiện tại để tạo</li>
        )}
      </ul>

      {msg && <div className="culist-msg" data-testid="culist-msg">{msg}</div>}
      <div className="culist-note">
        Nạp chỉ thêm cue vào danh sách của bài — không tạo lần xuất hiện nào trên timeline.
      </div>
    </div>
  );
}
