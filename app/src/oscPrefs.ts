// The two facts the OSC listener needs to survive a restart, kept out of the
// document: which port this machine listens on, and whether the operator turned
// the listener off.
//
// The listener is up as soon as the app opens. Turning it off is a deliberate
// act, and it has to stick: an auto-start that ignored the switch would make the
// stop button look broken on the next launch.

const PORT_KEY = 'osc.inPort';
const OFF_KEY = 'osc.inOff';
export const DEFAULT_OSC_PORT = 7000;

/** A usable port from stored text, or the default. */
export function readOscPort(raw: string | null | undefined): number {
  const n = Number(String(raw ?? '').trim());
  return Number.isFinite(n) && n >= 1 && n <= 65535 ? Math.trunc(n) : DEFAULT_OSC_PORT;
}

/** True when the operator's last act was to stop the listener. */
export function readAutoOff(raw: string | null | undefined): boolean {
  return raw === '1';
}

function store(): Storage | null {
  return typeof localStorage === 'undefined' ? null : localStorage;
}

export const oscPrefs = {
  port: (): number => readOscPort(store()?.getItem(PORT_KEY)),
  autoOff: (): boolean => readAutoOff(store()?.getItem(OFF_KEY)),
  savePort(port: number): void { store()?.setItem(PORT_KEY, String(port)); },
  setAutoOff(off: boolean): void { store()?.setItem(OFF_KEY, off ? '1' : '0'); },
};
