import time, sys
sys.path.insert(0,"/var/folders/qr/r1x_kf456nb5v6shtg_48cm00000gn/T/kilo")
import oscprobe as P
for clip in (1,2,3,4,5):
    a=f"/composition/layers/1/clips/{clip}/connect"
    P.mark(f"STOP test L1 C{clip}")
    P.send(a,1); time.sleep(1.2); P.send(a,0); time.sleep(1.2)
P.mark("done")
