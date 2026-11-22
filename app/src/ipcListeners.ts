type Unlisten = () => void;

/** Own the subscriptions registered by one effect invocation. */
export function ipcListeners() {
  let disposed = false;
  const subscriptions = new Set<Unlisten>();
  return {
    get disposed() { return disposed; },
    async track(registration: Promise<Unlisten>) {
      const off = await registration;
      if (disposed) off();
      else subscriptions.add(off);
    },
    dispose() {
      disposed = true;
      for (const off of subscriptions) off();
      subscriptions.clear();
    },
  };
}
