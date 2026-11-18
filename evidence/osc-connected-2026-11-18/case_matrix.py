import time, sys
sys.path.insert(0, "/var/folders/qr/r1x_kf456nb5v6shtg_48cm00000gn/T/kilo")
import oscprobe as P

L1C1 = "/composition/layers/1/clips/1/connect"
L1C2 = "/composition/layers/1/clips/2/connect"
L1C3 = "/composition/layers/1/clips/3/connect"
L2C1 = "/composition/layers/2/clips/1/connect"

def tap(addr, hold_ms, label):
    P.mark(label)
    P.send(addr, 1)
    time.sleep(hold_ms / 1000.0)
    P.send(addr, 0)
    time.sleep(1.0)

P.mark("CASE A: tap 100ms")
tap(L1C1, 100, "A press")

P.mark("CASE B: hold 2000ms")
tap(L1C1, 2000, "B press")

P.mark("CASE C: hold past clip end (9s, no release)")
P.send(L1C1, 1)
time.sleep(9.0)
P.send(L1C1, 0)
time.sleep(1.0)

P.mark("CASE D: replace with another clip in same layer")
P.send(L1C1, 1)
time.sleep(0.8)
P.send(L1C2, 1)
time.sleep(1.2)
P.send(L1C2, 0)
time.sleep(1.0)

P.mark("CASE E: two layers then column switch")
P.send(L1C1, 1)
P.send(L2C1, 1)
time.sleep(1.0)
P.send("/composition/columns/2/connect", 1)
time.sleep(2.0)
P.send("/composition/columns/2/connect", 0)
P.send(L1C1, 0)
P.send(L2C1, 0)
time.sleep(1.0)

P.mark("cleanup")
for a in (L1C1, L1C2, L1C3, L2C1):
    P.send(a, 0)
time.sleep(0.5)
P.mark("done")
