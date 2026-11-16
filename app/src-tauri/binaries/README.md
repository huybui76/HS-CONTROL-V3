# FFmpeg sidecars

`Convert nhạc` calls FFmpeg. Put the binaries here, named with the Rust target
triple so Tauri (and the app at runtime) can find them:

```
app/src-tauri/binaries/
  ffmpeg-aarch64-apple-darwin
  ffprobe-aarch64-apple-darwin
  ffmpeg-x86_64-apple-darwin
  ffprobe-x86_64-apple-darwin
  ffmpeg-x86_64-pc-windows-msvc.exe     (Windows)
  ffprobe-x86_64-pc-windows-msvc.exe
```

`uname -m` prints `arm64` on Apple Silicon (use the `aarch64-apple-darwin`
name) and `x86_64` on Intel.

## Download (macOS static builds)

```bash
# Apple Silicon
curl -L https://www.osxexperts.net/ffmpeg71arm.zip        -o /tmp/ffmpeg-arm.zip
# Intel
curl -L https://www.osxexperts.net/ffmpeg71intel.zip      -o /tmp/ffmpeg-intel.zip
```

Or use Homebrew and copy the binaries:

```bash
brew install ffmpeg
cp "$(brew --prefix)/bin/ffmpeg"  app/src-tauri/binaries/ffmpeg-aarch64-apple-darwin
cp "$(brew --prefix)/bin/ffprobe" app/src-tauri/binaries/ffprobe-aarch64-apple-darwin
chmod +x app/src-tauri/binaries/ffmpeg-* app/src-tauri/binaries/ffprobe-*
```

The Homebrew build is dynamically linked against its own libraries, so it only
works on a machine that has them. For distribution, use a static build (the
`osxexperts` zips above, or `ffmpeg` from `evermeet.cx`) and verify with
`otool -L ffmpeg-aarch64-apple-darwin` (it should list only system libraries).

## If the binaries are missing

The app falls back to `ffmpeg`/`ffprobe` on `PATH` (so a developer with Homebrew
works out of the box). When neither is found, the dialog shows `FFmpeg ✗`, the
message says where the files belong, and **Convert** stays disabled — nothing is
guessed or silently skipped.

## Why not `bundle.externalBin`

Declaring them there makes `tauri-build` copy the files on every build, and it
fails outright when they are absent. This repository does not vendor binaries, so
the sidecar is looked up at runtime instead (next to the executable, then
`RESOURCE_DIR`, then `PATH`).
