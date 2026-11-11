#!/usr/bin/env python3
"""Independent analysis of a WAV: frequency, duration, RMS, THD+N, alias energy.

Deliberately uses numpy FFT with parabolic peak interpolation and a Hann window.
It shares no code with the Rust resampler.
"""
import numpy as np, wave, sys, json

def read_wav(path):
    with wave.open(path,'rb') as w:
        sr=w.getframerate(); ch=w.getnchannels(); sw=w.getsampwidth()
        n=w.getnframes(); raw=w.readframes(n)
    if sw!=2: raise SystemExit(f"only 16-bit supported, got {sw*8}")
    a=np.frombuffer(raw,dtype='<i2').astype(np.float64)/32768.0
    if ch>1: a=a.reshape(-1,ch).mean(axis=1)
    return a, sr

def dominant_hz(x, sr, search=None):
    """Parabolically-interpolated FFT peak, refined by windowing a long block."""
    n=len(x)
    # use the whole signal; skip the first/last 5% to avoid transient edges
    a=x[int(n*0.05):int(n*0.95)]
    N=1<<int(np.ceil(np.log2(len(a))))
    win=np.hanning(len(a))
    spec=np.abs(np.fft.rfft(a*win,N))
    freqs=np.fft.rfftfreq(N,1.0/sr)
    mag=spec.copy()
    if search:
        lo,hi=search
        mask=(freqs>=lo)&(freqs<=hi)
        idx=np.argmax(np.where(mask,mag,-1))
    else:
        idx=int(np.argmax(mag[1:]))+1
    # parabolic interpolation on log magnitude
    if 0<idx<len(mag)-1:
        y0,y1,y2=np.log(mag[idx-1]+1e-30),np.log(mag[idx]+1e-30),np.log(mag[idx+1]+1e-30)
        d=0.5*(y0-y2)/(y0-2*y1+y2) if (y0-2*y1+y2)!=0 else 0.0
    else: d=0.0
    df=freqs[1]-freqs[0]
    return float((idx+d)*df)

def rms(x): return float(np.sqrt(np.mean(x*x)))

def thd_plus_n(x, sr, f0):
    """Energy outside a narrow band around f0, relative to energy at f0."""
    n=len(x); a=x[int(n*0.05):int(n*0.95)]
    N=1<<int(np.ceil(np.log2(len(a))))
    spec=np.abs(np.fft.rfft(a*np.hanning(len(a)),N))**2
    freqs=np.fft.rfftfreq(N,1.0/sr)
    band=(freqs>f0*0.97)&(freqs<f0*1.03)
    tot=spec.sum(); fund=spec[band].sum()
    return float(np.sqrt(max(tot-fund,0.0)/max(fund,1e-30)))

def band_energy(x, sr, lo, hi):
    n=len(x); a=x[int(n*0.05):int(n*0.95)]
    N=1<<int(np.ceil(np.log2(len(a))))
    spec=np.abs(np.fft.rfft(a*np.hanning(len(a)),N))**2
    freqs=np.fft.rfftfreq(N,1.0/sr)
    m=(freqs>=lo)&(freqs<=hi)
    return float(spec[m].sum())

if __name__=='__main__':
    path=sys.argv[1]
    f0=float(sys.argv[2]) if len(sys.argv)>2 else None
    x,sr=read_wav(path)
    dur=len(x)/sr
    res={'path':path,'sample_rate':sr,'frames':len(x),'duration_secs':dur,'rms':rms(x),
         'peak':float(np.max(np.abs(x)))}
    if f0:
        res['f0_nominal']=f0
        res['f0_measured']=dominant_hz(x,sr,(f0*0.8,f0*1.2))
        res['freq_error_pct']=(res['f0_measured']-f0)/f0*100.0
        res['thdn']=thd_plus_n(x,sr,res['f0_measured'])
    print(json.dumps(res,indent=1))
