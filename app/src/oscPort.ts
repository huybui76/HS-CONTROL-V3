// Port and address handling for the OSC input listener.
//
// Extracted from the panel so the rules can be tested without a socket or a DOM.

/**
 * Which port the listener should actually attempt.
 *
 * It is always the port the operator typed. There is deliberately no fallback to
 * "the next free port": the port is not a preference, it is half of a route. A
 * media server sends to a *fixed* port, so a listener that quietly binds something
 * else receives nothing while reporting that it is running. That exact silent
 * substitution is what made 7000 appear to become 7002.
 *
 * `null` means the field is not a usable port yet; the caller should not attempt a
 * bind and should leave the last error visible.
 */
export function portToBind(text: string | number | null | undefined): number | null {
  const n = typeof text === 'number' ? text : Number(String(text ?? '').trim());
  if (!Number.isFinite(n)) return null;
  const p = Math.trunc(n);
  if (p < 1 || p > 65535) return null;
  return p;
}

/**
 * The port an address string is listening on, e.g. `0.0.0.0:7000` → 7000.
 *
 * The status line reports the truth from the bound socket rather than echoing the
 * field, so "listening on X" can never disagree with the operating system.
 */
export function boundPort(bind: string | null | undefined): number | null {
  if (!bind) return null;
  const m = /:(\d{1,5})$/.exec(bind.trim());
  if (!m) return null;
  const p = Number(m[1]);
  return p >= 1 && p <= 65535 ? p : null;
}

/**
 * Turn a bind failure into something an operator can act on.
 *
 * "Address already in use" is the common case and the least self-explanatory: the
 * useful fact is which port, and that another program is holding it — usually the
 * media server that was expected to be the *sender*.
 */
export function describeBindError(port: number, message: string): string {
  const m = String(message ?? '');
  if (/address already in use|EADDRINUSE/i.test(m)) {
    return `Cổng ${port} đang bị chương trình khác giữ. `
      + 'Tắt chương trình đó, hoặc đổi cổng ở cả hai phía (Resolume: Preferences → OSC).';
  }
  if (/permission denied|EACCES/i.test(m)) {
    return `Không có quyền mở cổng ${port}. Chọn cổng trên 1024.`;
  }
  if (/cannot assign|EADDRNOTAVAIL/i.test(m)) {
    return `Địa chỉ không dùng được cho cổng ${port}. Để trống host để nghe mọi giao diện.`;
  }
  return m || `Không mở được cổng ${port}.`;
}

/** What the port field should display: the bound port when listening, else input. */
export function portDisplayText(requested: string, bind: string | null | undefined, listening: boolean): string {
  if (!listening) return requested;
  const p = boundPort(bind);
  return p === null ? requested : String(p);
}
