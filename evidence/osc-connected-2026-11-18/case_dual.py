import time, sys
sys.path.insert(0,"/var/folders/qr/r1x_kf456nb5v6shtg_48cm00000gn/T/kilo")
import oscprobe as P
L=lambda n:f"/composition/layers/1/clips/{n}/connect"
P.mark("T1: two clips same layer, same instant")
P.send(L(1),1); P.send(L(2),1); time.sleep(1.2); P.send(L(1),0); P.send(L(2),0); time.sleep(1.0)
P.mark("T2: two clips different layers, same instant")
P.send(L(3),1); P.send("/composition/layers/2/clips/1/connect",1); time.sleep(1.5)
P.mark("T3: clear twice")
P.send("/composition/layers/1/clear",1); time.sleep(0.3); P.send("/composition/layers/1/clear",1); time.sleep(1.0)
P.send("/composition/layers/2/clear",1); time.sleep(1.0)
P.mark("done")
