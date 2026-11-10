# Audio architecture note — device enumeration is not allowed to block the show

**Date:** 2026-11-11 · **Status:** hazard reproduced and designed around

## The hazard (measured on this host)

`evidence/` — `proto_adev` run:

```
=== audio device enumeration (bounded) ===
  enumeration did NOT complete within 5s
RESULT: CoreAudio device query blocked; must not run on the show thread
        and the app must fall back to the system default silently.
```

Reproduced twice. The default output device on this machine is a Bluetooth headset
(`Enco Buds`, 44100 Hz), and `cpal::HostTrait::output_devices()` **fails to return at
all** while it is the default. Earlier in Phase 2 the same code succeeded in 3 s
against `MacBook Pro Speakers`.

This is the single most dangerous class of bug for a show controller: a device query
on the wrong thread freezes the UI, and a blocking call during playback freezes
the transport.

## Rules this imposes on the design

1. **No audio device enumeration on the show/UI thread. Ever.** Enumeration runs on
   a worker thread and reports through a channel with a timeout.
2. **Enumeration failure is never fatal.** If probing times out, the engine falls
   back to opening the *system default* device directly and reports
   `device_enumeration_unavailable` in diagnostics. Playback must still start.
3. **The transport may not depend on the audio device.** The clock is independent;
   audio attaches to it when available and detaches without stopping the show.
4. **Device hot-plug is asynchronous.** Bluetooth devices appear and disappear
   mid-show; a device disappearing must degrade to "silent", never to "stopped".
5. **No `AVAudioEngine` *requirement*.** The core must build and run without any
   audio backend at all (headless tests, CI, and a machine with broken audio), which
   is also what keeps it portable to Windows later.

## Platform boundary

Audio lives behind a small trait in the core so the backend can be replaced without
touching the scheduler:

```rust
pub trait AudioBackend: Send {
    fn describe(&self) -> BackendInfo;              // name, sample rate, channels
    fn start(&mut self, sink: Box<dyn AudioSink>) -> Result<(), AudioError>;
    fn stop(&mut self);
    fn clock_ref(&self) -> Option<Box<dyn AudioClockRef>>; // device playhead
}
```

`AudioSink` is the callback the backend invokes; the core renders from the master
clock inside it. No macOS type crosses this boundary, so a Windows backend is a new
implementation of two traits, not a rewrite.
