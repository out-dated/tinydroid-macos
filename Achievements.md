# Achievements and Todos — tinydroid-macos

Port of [zhinea/tinydroid](https://github.com/zhinea/tinydroid) to macOS on Intel (x86_64).
Everything is compiled on GitHub Actions only; the Mac is for downloading and testing builds.

## Milestones achieved

| # | Milestone | Status | Where / evidence |
|---|---|---|---|
| 1 | Program compiles and `--help` runs | Done | `macos-port` run 11 (`cargo build --profile quick -p tinydroid`, `--help` smoke test). Unit tests: host 24/24, core 243/243 (11 ignored). |
| 2 | `--serve 8080` shows the Android home screen | Done | Image + Java parts built on ubuntu-24.04 (`tools/dev/setup.sh`, `tools/dev/java.sh`), served from the macOS build; home screen captured at 720x1280 (46 MB RAM shown). |
| 3 | Simple APK without native code installs and opens | Done | `tests/hello` installed with `--app` and launched; view tree shows the full activity (`Hello Tinydroid`). |
| 4 | APK with arm64 native libraries works | Done | `tests/macnative` loads `lib/arm64-v8a/libmacnative.so`; JNI returns `value=42 name=arm64-native-ok`. |
| 5 | Native macOS window, sound, GPU for games | In progress (this change) | Cocoa window (`host/src/mac/window.rs`), CoreAudio speaker (`host/src/mac/sound.rs`), CGL/OpenGL 4.1 driver (`host/src/mac/gl.rs`); default `./tinydroid` opens the native window instead of localhost:8080. |

Earlier fixed blockers (runs 1-10): macOS host layer (`host/src/mac/`), `getdirentries64` basep pointer, `siginfo_t` `si_addr` offset 24, SIGBUS trapping in the JIT test harness, self-contained `code.rs` for the core tests.

## Verified on the real Mac (build from run 11)

- `./tinydroid --help` prints the options and exits 0.
- `./tinydroid --serve 8080` renders the Android 11 home screen.
- `tests/hello.apk` opens to its activity.
- `tests/macnative.apk` runs ARM64 JNI code.

## Todos (open, not faked)

- [ ] Verify the new native window, sound and `--gl gpu` on the Mac (window shows frames, mouse/touch, keyboard/game keys, fullscreen, APK picker, CoreAudio output, CGL green screen from `tests/macgl.apk`).
- [ ] Direct-to-window GPU presentation (the GPU currently renders offscreen; frames are fetched and drawn by the window).
- [ ] Drag and drop of APK files onto the native window (the home screen "Open APK" picker works).
- [ ] Clipboard copy from an app (paste into an app via Cmd+V is implemented; copy out is not).
- [ ] Native window resume across app switch: the window is recreated for the next app instead of being inherited.
- [ ] `--link` URL scheme registration (`Info.plist` bundle + LaunchServices).
- [ ] macOS sample profiler (`TINYDROID_CPU`/`TINYDROID_HEAP`) details.
- [ ] RAM-backed cache equivalent to Linux `/dev/shm` (per-user temp folder is used).
- [ ] Cold packing: one intermittent `cold memory: touched the heap while holding its lock` abort was seen once in a script run; needs a reproduction and a fix.
- [ ] Integration test suite (`tests/all.sh` subset) on a real Mac.
- [ ] Native window verification of `--gl auto` picking the card for games.
