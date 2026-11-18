import socket, struct, threading, time, sys, os

LISTEN_PORT = 7000
SEND_PORT = 7001
LOG = str(Path(__file__).with_name("osc_evidence.log")) if False else __file__.rsplit("/",1)[0] + "/osc_evidence.log"
t0 = time.monotonic()
lock = threading.Lock()

def now_ms():
    return (time.monotonic() - t0) * 1000.0

def pad(b):
    b += b"\x00"
    return b + b"\x00" * ((4 - len(b) % 4) % 4)

def enc(addr, args=()):
    out = pad(addr.encode())
    tags = ","
    body = b""
    for a in args:
        if isinstance(a, bool):
            tags += "T" if a else "F"
        elif isinstance(a, int):
            tags += "i"; body += struct.pack(">i", a)
        elif isinstance(a, float):
            tags += "f"; body += struct.pack(">f", a)
        else:
            tags += "s"; body += pad(str(a).encode())
    return out + pad(tags.encode()) + body

def read_osc(data):
    def s_at(i):
        j = data.index(b"\x00", i)
        return data[i:j].decode(errors="replace"), j + 1 + ((4 - (j + 1 - i) % 4) % 4) if False else None
    # simple manual parse
    i = 0
    j = data.index(b"\x00", i)
    addr = data[i:j].decode(errors="replace")
    i = i + ((j - i + 4) // 4) * 4
    tags = ""
    if i < len(data) and data[i:i+1] == b",":
        j = data.index(b"\x00", i)
        tags = data[i+1:j].decode(errors="replace")
        i = i + ((j - i + 4) // 4) * 4
    args = []
    for tag in tags:
        if tag == "i":
            args.append(struct.unpack(">i", data[i:i+4])[0]); i += 4
        elif tag == "f":
            args.append(round(struct.unpack(">f", data[i:i+4])[0], 4)); i += 4
        elif tag in "TF":
            args.append(tag == "T")
        elif tag == "s":
            j = data.index(b"\x00", i)
            args.append(data[i:j].decode(errors="replace"))
            i = i + ((j - i + 4) // 4) * 4
        else:
            return addr, ["?" + tag]
    return addr, args

def log(line):
    with lock:
        with open(LOG, "a") as f:
            f.write(line + "\n")

rx = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
rx.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
rx.bind(("0.0.0.0", LISTEN_PORT))
tx = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)

def recv_loop():
    while True:
        data, src = rx.recvfrom(65535)
        try:
            addr, args = read_osc(data)
        except Exception as e:
            addr, args = "<unparsed>", [str(e)]
        ms = now_ms()
        line = f"{ms:10.1f}  RX    {addr} {args}"
        print(line, flush=True)
        log(line)

threading.Thread(target=recv_loop, daemon=True).start()

def send(addr, *args):
    ms = now_ms()
    line = f"{ms:10.1f}  SEND  {addr} {list(args)}"
    print(line, flush=True)
    log(line)
    tx.sendto(enc(addr, args), ("127.0.0.1", SEND_PORT))

def mark(text):
    ms = now_ms()
    line = f"{ms:10.1f}  #### {text}"
    print(line, flush=True)
    log(line)
