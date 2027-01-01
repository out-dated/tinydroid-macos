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
| 5 | Native macOS window, sound, GPU for games | Done (basic window, sound code, GL) | Cocoa window (`host/src/mac/window.rs`), CoreAudio speaker (`host/src/mac/sound.rs`), CGL/OpenGL 4.1 driver (`host/src/mac/gl.rs`); default `./tinydroid` opens the native window instead of localhost:8080. Run 13: `--gl gpu` logs `the graphics card draws: Intel HD Graphics 5000 OpenGL Engine (Intel Inc.), 4.1 INTEL-18.8.16`; `tests/macgl.apk` renders green. Run 14: default window with memory packing on stays up and shows the home screen (cold lock reentry fixed). Run 16: window frame delivery uses a whole-band copy and `CALayer` contents (no synchronous `display`), ~2x faster for video/games. |

Earlier fixed blockers (runs 1-10): macOS host layer (`host/src/mac/`), `getdirentries64` basep pointer, `siginfo_t` `si_addr` offset 24, SIGBUS trapping in the JIT test harness, self-contained `code.rs` for the core tests.

## Verified on the real Mac

- Run 11 binary: `--help`, `--serve 8080` home screen, `tests/hello.apk`, `tests/macnative.apk`.
- Run 13 binary: `--gl gpu` on the Intel HD Graphics 5000 (OpenGL 4.1); `tests/macgl.apk` shows the green cleared screen.
- Run 14 binary: default window (no options) shows the Android home screen; Java heap is packed (`+1 packed`) without the earlier `cold memory: touched the heap while holding its lock` abort. Cause: macOS `page::drop` called `libc::madvise`, which hit our own interposed `madvise` hook, which calls `cold::dropped` → `hold()` on the thread already holding the cold lock. Fixed by using raw syscalls in `page::drop` and `page::there` (as Linux does).
- Run 16 binary: window opens and runs a game; headless intro video of Payback 2 plays at a steady 30 fps (`idle` pacing); in the window it ran at ~22-31 fps (was ~14 fps before the `CALayer`/memcpy change). The `to the window` ledger item is still ~9-12 ms per 1280x720 frame; not yet optimised further.

## Payback 2 (net.apex_designs.payback2 2.104.12.4) — finding

- The APK starts, plays its ~52 s intro video (VideoPlayerActivity), then MyNativeActivity shows the standard Google Play services error dialog: "Payback 2 won't run without Google Play services, which are not supported by your device." (OK button).
- Tinydroid has no Google Play services and does not pretend to (docs/usage.md, "No Google services"). Apps that require Play services do not run. This APK therefore does not reach gameplay in tinydroid as built.
- Behind the dialog the native engine (libpayback2.so, EGL/GLES) runs and repaints a black 1280x720 frame at ~10-20 fps (window) / ~45 fps (headless, `trial` 2 threads). Why it renders black and whether gameplay would work after OK was not established; script `tap` is refused for release apps by policy, and GUI clicking was unreliable while the Mac was in use.
- To get Payback 2 at 60 fps we would need an APK version that does not require Google Play services (or the user's decision on how to handle that), and further speed work (see Todos).

## Payback 2 after clicking OK (local test with the run 16 binary)

- The GMS dialog can be dismissed: a WebSocket client on the `--serve 8099` screen (built as /tmp/wsclient.c, not in the repo) sent a touch at the OK button (bbox 919,428-954,447; click at 936,437), like a click on that button in a window. After that the log shows the game engine running: `libpayback2.so` loads, OpenGL calls appear, and steady fps lines (about 40-55 fps) appear.
- The frames sent after OK in serve mode are still black: Payback 2 renders into its own EGL window surface, and serve mode has no native window (`gl` surface 0). So visible gameplay in serve mode was not confirmed.
- In serve mode (after OK) the ledger shows ~52-55 fps (18.0-18.5 ms per frame): ARM ~3 ms, system functions ~8 ms (40 calls), drawing ~2.5 ms, to the window ~2.6-2.8 ms, idle ~1.5-2 ms. The video phase runs ~30 fps in serve mode. These numbers include the serve frame encoding, not just the game.

## Todos (open, not faked)

- [ ] Payback 2 / other GMS-dependent games: still need an APK version that runs without Play services (project does not add or fake GMS). Clicking the dialog OK works (via the served screen), but the game renders into its EGL window surface, which serve mode does not provide; visible gameplay needs the native window.
- [ ] "to the window" cost: still ~9-12 ms per 1280x720 frame on macOS. Check why the whole-band memcpy path still reports ~9 ms (maybe not hit, or band copies + `G` lock), then optimise.
- [ ] Direct-to-window GL presentation (macOS): the GPU currently renders offscreen with CGL; frames are read back, composited on the CPU and drawn via `CALayer`. Payback 2's native EGL window surface should be able to present straight into the window (like Windows `host/src/win/gl.rs`), removing `drawing` + `to the window` costs.
- [ ] Drag and drop of APK files onto the native window (the home screen "Open APK" picker works).
- [ ] Clipboard copy from an app (paste into an app via Cmd+V is implemented; copy out is not).
- [ ] Native window resume across app switch: the window is recreated for the next app instead of being inherited.
- [ ] `--link` URL scheme registration (`Info.plist` bundle + LaunchServices).
- [ ] macOS sample profiler (`TINYDROID_CPU`/`TINYDROID_HEAP`) details.
- [ ] RAM-backed cache equivalent to Linux `/dev/shm` (per-user temp folder is used).
- [ ] Integration test suite (`tests/all.sh` subset) on a real Mac.
- [ ] Native window verification of `--gl auto` picking the card for games.
- [ ] Verify mouse/touch, keyboard/game keys, fullscreen (Cmd+F), rotate (Cmd+R), home (Cmd+H), APK picker, Cmd+V and sound output in the native window (only the timed home screen, picker code and the green GL test have been exercised so far).
