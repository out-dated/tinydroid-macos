# tinydroid-macos progress

Port of [zhinea/tinydroid](https://github.com/zhinea/tinydroid) to macOS on Intel (x86_64).
Upstream base: `ea993ef78d740dcbbffb0126f74e7457a9987401` (branch `main`).
Everything is compiled on GitHub Actions only; the local Mac is for downloading and running builds.

## Rules kept

- LICENSE and NOTICE stay in the tree and in every artifact; no release is published.
- One device per computer and the automation limits (only debuggable apps can be automated, no root, no fake device identity, real-computer check) stay enforced.
- No SDK files, system images, tokens or keys are committed. Build artifacts go to `builds/` (ignored) and CI artifacts are short-lived.
- Nothing is stubbed or skipped just to make CI green. Unimplemented items are listed below.

## Current status

See [Achievements.md](Achievements.md) for the milestone/Todo summary.

- [x] Read README, LICENSE, NOTICE and `docs/` (`README`, `building`, `architecture`, `testing`, `usage` referenced).
- [x] Read host/core layout, platform layers (`host/src/unix`, `host/src/win`), build scripts and CI workflows.
- [x] Private repo `out-dated/tinydroid-macos` created and confirmed private; `upstream` remote added; history kept.
- [x] Step 1 plan approved by user.
- [x] Step 2 CI workflow (ubuntu-24.04 image/Java job + macos-15-intel Rust/test/package job) created; macOS runs 1-4 fixed build errors; next run after code.rs self-contained fix.
- [x] GitHub Actions billing block resolved: repo made public (user instruction), public-repo minutes are free.
- [x] Milestone 1 (compile): macOS `cargo build --profile quick -p tinydroid` succeeded in run 6.
- [ ] Milestone 1 (unit tests): host 24/24 pass; core 239/254 pass, 4 `little_room` tests failed because the self-contained `siginfo_t` in `host/src/mac/code.rs` had an extra pad field so `si_addr` was read at offset 32 instead of 24; fixed, rerunning.
- [x] macOS host layer added under `host/src/mac/` (Mach/libproc sockets, fs, page, code, one-device claim, browser, link, no-window mode); native Cocoa window/CoreAudio and CGL GPU are still TODOs.
- [ ] Milestone 1: program compiles and `--help` runs.
- [x] Milestone 2: `--serve 8080` shows Android home screen (verified on the Mac, 720x1280, 46 MB RAM).
- [x] Milestone 3: simple APK without native code installs and opens (`tests/hello.apk`).
- [x] Milestone 4: APK with arm64 native libraries works (`tests/macnative.apk`: `value=42 name=arm64-native-ok`).
- [x] Run 11 succeeded: 24 host tests + 243 core tests, artifact downloaded and tested locally.
- [ ] Milestone 5: native macOS window, CoreAudio sound and CGL OpenGL for games (implemented in this change; CI and Mac check pending).

## Step 1 plan: platform dependencies and macOS replacements

### Host platform layer (`host/src`)

| Area | Linux/Windows dependency today | macOS replacement |
|---|---|---|
| Module selection (`main.rs`, `unix/mod.rs`) | `unix/` is compiled for all Unix but assumes Linux (`/proc`, `memfd_create`, raw syscalls, epoll, X11); Windows has `win/` | Add `host/src/mac/` selected by `#[cfg(target_os = "macos")]` and `#[cfg(target_os = "macos")]` branches in `main.rs`; keep `unix/` for Linux. |
| `/proc` process/memory stats (`unix/mod.rs`) | `/proc/self/maps`, `statm`, `status`, `smaps`, `smaps_rollup`, `io`, `/proc/meminfo`, `/etc/timezone`, `/etc/localtime` | Mach/libproc/BSD: `mach_task_self()` + `task_info` (`task_vm_info`/`mach_task_basic_info`) for resident/footprint, `getrusage`, `proc_pid_rusage`, `host_statistics64` / `sysctl` (`hw.memsize`, `hw.ncpu`, `vm.page_free_count`), `mach_vm_region_recurse` for maps, `mach_absolute_time`/`clock_gettime`, `CFTimeZone`/`localtime_r` for zone, `getrusage`/`clock_gettime` for CPU. |
| `exact()` / `userfaultfd` | Linux 6.7 `userfaultfd` to map file pages exactly | No macOS equivalent; make it a no-op on macOS and document that file-page overmapping may remain. |
| `random`, `private`, `seal`/`unseal` | `/dev/urandom`, `OpenOptionsExt::mode(0600)`, no-op sealing | `/dev/urandom` (or `arc4random_buf`), `OpenOptionsExt::mode(0600)`, same per-user file protection; Keychain-backed sealing is a later option (not required for milestones 1-4). |
| `forget`, memory reclaim | `madvise(MADV_DONTNEED)` and `/proc/self/pagemap` with `mincore` | `madvise` with macOS flags (`MADV_DONTNEED`/`MADV_FREE`), `mincore` (Darwin signature), `mach_vm_region`/`mach_vm_page_query` where dirty/private page classification is needed; `malloc_zone_pressure_relief` instead of `malloc_trim`. |
| One-device claim (`unix/one.rs`, `one.rs`) | `flock` + `fcntl` on `/dev/full`, `/proc/self/fd`, `/proc/self/mountinfo`, `statx` | Machine-wide `flock`/`fcntl` lock on shared character devices (`/dev/null` and `/dev/zero`, verified by `fstat` rdev), keeping the old fd across `exec` via an explicit inherited fd/env and `FD_CLOEXEC` for children; `whose()` via `F_GETLK` where supported; `again()` uses `std::env::current_exe()` and `CommandExt::exec`; `--program` child check uses `proc_pidpath`/`proc_pidinfo` (libproc) plus parent hold check. Must not weaken the one-device limit. |
| Real-computer check (`unix/real.rs`, `real.rs`) | Namespace/container checks (`/proc/self/ns/*`, `/.dockerenv`), DMI `chassis_asset_tag`, CPUID hypervisor/thermometer, `/sys/bus/pci` | `sysctl kern.hv_vmm_present` + CPUID leaf 1/0x40000000 hypervisor checks + `hw.model`/`machdep.cpu.brand_string`; container markers where applicable; `sysctl`/IOKit or `ioreg` for known virtual PCI vendors; GitHub Actions allowance only behind the existing `github` feature and only for known GitHub runner hardware (packages are built without it). Must still reject real VMs on the user's Mac. |
| JIT code memory (`unix/code.rs`) | `memfd_create`, `ftruncate`, `fallocate` hole punch, double `mmap`, Linux `ucontext_t` (`gregs[REG_RIP]`) in signal handler | Create a `shm`/temp-unlinked or Mach VM object, map once RW and once RX (aliases via `mach_vm_remap` or two `mmap`s of an unlinked tmp file in `$TMPDIR`), `fcntl(F_PUNCHHOLE)` / `madvise` to drop pages; macOS `ucontext_t` (`uc_mcontext->__ss.__rip`, GP regs, `__fs.__fpu_xmm*`), `sigaction` for `SIGSEGV`/`SIGBUS`/`SIGFPE`/`SIGILL`/`SIGTRAP`, `MAP_JIT`/`pthread_jit_write_protect_np` where required (Intel path). Fallback: interpreter only if executable mapping is refused (not a stub). |
| Page packing (`unix/page.rs`, `cold.rs`) | Raw Linux syscalls, `/proc/self/mem`, `/proc/self/pagemap`, `sbrk`/`mallopt`, Linux `ucontext_t`, `pthread_setname_np(t,name)` | Mach VM for own-task read/write of locked pages (`mach_vm_read_overwrite`/`mach_vm_write`, `mach_vm_protect`), `mincore`, `mach_vm_region`; `malloc_zone_*` instead of `mallopt`; macOS register access; `pthread_setname_np(name)` inside the new thread. If Mach access to `PROT_NONE` pages is restricted, disable cold packing cleanly (`prepare() -> None`) and record it as a TODO instead of faking it. |
| Signals/stack (`page.rs`, `prof.rs`, `core/src/fiber.rs`) | Linux `ucontext_t`/`REG_*`, `SIGPROF` sampling, `pthread_getcpuclockid`, `malloc_trim`, `/proc/self/maps`; fiber mmap uses Linux flags on non-Linux (`0x1000` happens to be Darwin `MAP_ANON`, verify) | macOS `ucontext_t` accessors, `thread_info(THREAD_BASIC_INFO)` for thread CPU clock (no `pthread_getcpuclockid`), `pthread_kill(..., SIGPROF)`, Mach region enumeration for base/maps, `malloc_zone_statistics`; keep fiber stack flags platform-specific (`MAP_PRIVATE | MAP_ANON` = `0x1002`). |
| Memory mapping in core (`core/src/heap.rs`, `core/src/a64/jit/test.rs`) | Linux raw `mmap` flags `0x4022` (`MAP_NORESERVE|MAP_ANON|MAP_PRIVATE`) and `madvise(..., 15)` (`MADV_NOHUGEPAGE`) | Platform constants: on macOS use `MAP_PRIVATE|MAP_ANON` (`0x1002`) and skip Linux-only `MADV_NOHUGEPAGE`; keep same heap behavior. Also fix test helper `0x22` flags. |
| File system (`unix/fs.rs`) | Linux raw syscalls (`SYS_getdents64`, `SYS_mmap`, etc.), `/dev/shm` tmpfs caches, `/proc/meminfo`, `dup3`, `sync_file_range`, `fallocate`, Linux `MAP_NORESERVE`, `/proc/self/mem` page I/O | libc/macOS calls: `getdirentries64` (raw struct parse, no libc malloc), `mmap`/`munmap`/`mprotect`/`mincore`, `mremap` emulated with `mach_vm_remap` (or copy), `dup2`+`FD_CLOEXEC` instead of `dup3`, `fcntl(F_PREALLOCATE)`/`F_PUNCHHOLE`, `fsync`/`F_BARRIERFSYNC` instead of `sync_file_range`, `sysctl` for free memory, per-user `$TMPDIR`/`_CS_DARWIN_USER_TEMP_DIR` cache directory (not RAM-backed; TODO if a RAM-backed equivalent is needed), Darwin `stat`/`statvfs` fields (`st_mtimespec`, etc.), `__error()`/`last_os_error`. Preserve `/system` read-only, 0700/0600 app files, symlink containment, `--share`. |
| Sockets/event loop (`unix/sock.rs`) | `SOCK_NONBLOCK|SOCK_CLOEXEC` at `socket()`, `epoll`/`eventfd`, `ppoll`, `MSG_NOSIGNAL`, `FIONREAD`, Linux UDP disconnect, `AF_INET` only | `socket()` + `fcntl` nonblock/CLOEXEC, `poll`/`kqueue` plus a nonblocking self-pipe for the socket/hands bell, `SO_NOSIGPIPE` (or ignore `SIGPIPE`) instead of `MSG_NOSIGNAL`, `poll` with timeout (or `kevent` timespec) instead of `ppoll`, `FIONREAD`, macOS `sockaddr_in` (`sin_len`) fields, UDP `part()` handling, resolvers from `/etc/resolv.conf` with `scutil`/`CFNetwork` fallback. Keep nonblocking semantics and error numbers expected by `vfs`/`net`. |
| Console (`console.rs`) | `termios`/`poll` (Unix) | Same libc calls on macOS; verify `termios` field types; no change to shell/console logic. |
| Process/program launching (`prog.rs`, `main.rs::again`) | `/proc/self/exe`, `ExitStatusExt`, `parent_id`; Linux `/proc` fd scanning | `std::env::current_exe()` for re-exec, `CommandExt::exec` on macOS, `ExitStatusExt::signal`/`parent_id` are available on macOS Unix; pass inherited fds explicitly; keep `--program` protocol and child cleanup. |
| Fonts (`fonts.rs`) | Linux font dirs, Windows dirs; `/proc`-free `names()` | Add macOS font folders (`/System/Library/Fonts`, `/System/Library/Fonts/Supplemental`, `/Library/Fonts`, `~/Library/Fonts`, asset fallback) and macOS font names (PingFang, Hiragino, STHeiti, Apple SD Gothic Neo, Apple Color Emoji, Arial Unicode, Helvetica, etc.); `.ttc` index handling already exists. |
| Native browser for WebView (`web.rs`, `unix/browser.rs`) | Linux `pipe2`, `prctl(PR_SET_PDEATHSIG)`, `F_SETPIPE_SZ`, `/proc` RSS; Chrome paths already include macOS app bundles | `pipe` + `FD_CLOEXEC` and explicit dup2 to fds 3/4 (Chrome DevTools pipe), no `PR_SET_PDEATHSIG` (Chrome exits when pipes close; add a monitor if needed), skip `F_SETPIPE_SZ`, `proc_pidinfo`/`proc_pid_rusage` or `ps` fallback for child RSS; keep browser sandbox/protections unchanged. |
| URL-scheme link handling (`unix/link.rs`) | `.desktop` file + `xdg-mime`, `/proc/self/fd` short socket paths | Short socket path under `$TMPDIR` (Darwin `sun_path` 104-byte limit) with `chmod 0600`; register a minimal `.app` bundle `Info.plist` with `CFBundleURLTypes` via `/usr/bin/lsregister` / LaunchServices for `--link`; if deferred, `--link` still works when invoked manually and this is listed as TODO (milestones 1-4 do not use it). |
| Window (`unix/window.rs`, `x11.rs`, `screen.rs`) | Raw X11 protocol over Unix socket, MIT-SHM `memfd_create`/`fallocate`, XKB, clipboard/drag-drop, `DISPLAY` check | New `host/src/mac/window.rs` + `screen.rs`: Cocoa/AppKit via Objective-C runtime FFI (`NSApplication`, `NSWindow`, custom `NSView`, `NSEvent`, `NSPasteboard`, `NSOpenPanel`, drag/drop, `NSScreen`, `toggleFullScreen`, backing scale). CoreGraphics bitmap context backed by our pixel buffer instead of MIT-SHM; `there()` checks a GUI WindowServer session; `--serve` and `--script` remain independent of AppKit. Later milestone 5. |
| Sound (`unix/sound.rs`) | ALSA `libasound.so.2` | CoreAudio AudioQueue/AudioUnit from `AudioToolbox.framework` (48 kHz stereo i16, bounded buffer, lazy open, close when quiet), loaded/linked only for native-window sound; `--serve` sends PCM over the WebSocket as today. Later milestone 5. |
| OpenGL on GPU (`unix/gl.rs`) | `dlopen("libEGL.so.1")` / `libGLESv2.so.2`; EGL pbuffer/contexts | macOS OpenGL via CGL/NSOpenGLContext (`OpenGL.framework`) with `Driver` implementation mapping contexts/functions; if not yet implemented, return a clear error and use the existing CPU renderer (`--gl cpu`), listed as TODO (not stubbed). |
| Profiling (`prof.rs`) | Linux ucontext gregs, `/proc/self/maps`, `pthread_getcpuclockid`, `mallinfo2`, `malloc_trim` | macOS ucontext/thread_info/Mach region/malloc zone wrappers; diagnostic script commands (`maps`/`smaps`/`malloc`) get macOS implementations or are explicitly unavailable with a message. |
| Tally/platform identity (`tally.rs`) | `linux` platform string | Report `macos` (with x86_64) while keeping the same privacy rules and opt-out; no fake platform claims. |
| Packaging/self-repair (`own.rs`, `vault.rs`, `disk.rs`) | `sync_file_range`, Linux `fsync` batching; image file list is OS-independent | macOS `fsync`/`F_BARRIERFSYNC`; keep `LICENSE`/`NOTICE`, image repair list and short-lived artifact rules unchanged. |

### Core audit

- `core/src/heap.rs` raw `mmap`/`madvise` flags must become platform-correct (see table).
- `core/src/fiber.rs` stack mmap flags must be confirmed/platform-correct for Darwin.
- `core/src/a64/hle.rs` `/proc/self/pagemap` and `core/src/a64/proc.rs` `/proc/self/mem` are diagnostic-only (`native` report/crash report); on macOS they fail gracefully today, and a Mach-based diagnostic fallback is a TODO, not required for milestones 1-4.
- `core` stays host-agnostic; no OS-specific calls added outside the host layer except the raw mmap constants above.

### Build/CI plan (Step 2)

Workflow `.github/workflows/macos-port.yml`, manual (`workflow_dispatch`) only, concurrency cancel-in-progress:

1. `ubuntu-24.04` job (timeout 60 min):
   - checkout; install `clang lld openjdk-17-jdk-headless zip unzip curl python3 e2fsprogs ca-certificates` (CI only, no local installs).
   - cache `~/tinydroid-tools` (and cargo registry) keyed by setup/tools hashes; run the project scripts `tools/dev/setup.sh -y` then `tools/dev/java.sh` to build the Android 11 system image and Java parts (`image/`, `home.apk`, `tinydroid.dex`, `translit66l.dat`, `words.arsc`).
   - build milestone APKs using unmodified `tests/apk.sh` (simple app `tests/hello`, native-lib app from existing tests) and include in the short-lived artifact.
   - upload `android-image` artifact (`image/` + test APKs, `retention-days: 1`).
2. `macos-15-intel` job (timeout 45 min, `needs: ubuntu`):
   - download `android-image` into `./image`;
   - install/configure stable Rust x86_64-apple-darwin; cache cargo registry + `target` keyed by `Cargo.lock`/source hash;
   - `cargo build --profile quick -p tinydroid` (tests/dev) and `cargo test --profile quick -p tinydroid-core -p tinydroid` (unit tests);
   - build distributable `cargo build --release -p tinydroid --no-default-features` (no test switches / no `github` feature in the artifact) and run headless smoke checks with the quick build where the CI runner allows it;
   - upload `.tar.gz` (`tinydroid`, `image/`, `LICENSE`, `NOTICE`) as short-lived artifact (`retention-days: 1`), never a GitHub Release.
   - After every run, query the run's billable macOS minutes via the Actions API and report them; stop after 5 failed macOS runs and report.

### Test loop (Step 4)

- Trigger with `gh workflow run macos-port.yml --ref main`, watch with `gh run watch`, read failures with `gh run view --log-failed`.
- Download artifact: `gh run download <run> -n <artifact> -D builds`, unpack under `builds/`, run `./tinydroid --serve 8080 --sys image --data storage`, open `http://localhost:8080` via local screenshot, check the milestone, collect stderr/logs/crash reports, fix, commit, push, repeat.
- `builds/` stays untracked; no SDK/image/keys committed.

## Milestones

1. **Compiles and `--help` runs** — macOS host layer compiles, `cargo test` unit tests run, `--help` exits 0.
2. **`--serve 8080` shows Android home screen** — image + Java parts from CI artifact, home screen renders in browser over localhost.
3. **Simple APK installs and opens** — debuggable APK without native code installs via `--script`/drag or file copy and launches to its activity.
4. **APK with arm64 native libraries works** — JIT/executable mapping and signal-based trap handling verified with an app that loads `lib/arm64-v8a/*.so`.
5. **Later: native window and sound** — Cocoa window + CoreAudio port.

## TODOs (explicit, not faked)

- [ ] macOS `--link` browser URL scheme registration (`Info.plist` bundle + LaunchServices) if not done before milestone 4.
- [ ] macOS `--gl gpu` CGL/OpenGL driver if not completed; CPU renderer must remain the safe default.
- [ ] Mach VM page packing implementation if `PROT_NONE` access differs; cold packing may be disabled cleanly with a visible message until implemented.
- [ ] Sample-based profiler (`TINYDROID_CPU`/`TINYDROID_HEAP`) macOS register/thread-clock details.
- [ ] RAM-backed cache equivalent to Linux `/dev/shm` (macOS per-user temp fallback until then).
- [ ] Native window/sound (milestone 5).
- [ ] Native arm64 host not required (Intel x86_64 target only); wasm/Windows/Linux builds should not regress if feasible.
- [ ] Run macOS integration tests (`tests/all.sh` subset) once a device can start on the CI runner; real Mac manual checks for milestones 1-4.

## Run log

| Run | Workflow run | macOS minutes | Result / milestone |
|---|---|---|---|
| 1 | https://github.com/out-dated/tinydroid-macos/actions/runs/53013793013 | ~6 macOS min (job 5m56s) | Failed at cargo build: duplicate `c_void` import in host/src/mac/page.rs; Ubuntu image + Java + APKs succeeded |
| 2 | https://github.com/out-dated/tinydroid-macos/actions/runs/53015084239 | ~6 macOS min (job 5m56s) | Failed at cargo build: 3 type/unsafe errors in host/src/mac |
| 3 | https://github.com/out-dated/tinydroid-macos/actions/runs/53016348312 | ~6 macOS min (job 5m49s) | Failed at cargo build: moved `env` in languages() in host/src/mac/mod.rs |
| 4 | https://github.com/out-dated/tinydroid-macos/actions/runs/53017513845 | ~6 macOS min (job 5m51s) | Failed at cargo build: `open` extern signature in host/src/mac/code.rs; core built with warnings only |
| 5 | https://github.com/out-dated/tinydroid-macos/actions/runs/53018916871 | 0 macOS min (job not started) | BLOCKED by GitHub billing/spending limit; macOS job skipped; 4 failed macOS runs so far |
| 6 | https://github.com/out-dated/tinydroid-macos/actions/runs/53077499576 | ~13 macOS min | Repo made public; cargo build succeeded; unit tests failed linking core example `a64` (included Linux code.rs); fixed in next commit |
| 7 | https://github.com/out-dated/tinydroid-macos/actions/runs/53079267396 | ~12 macOS min | Unit tests compile and run; 23/24 host tests pass; `os::fs::tests::a_cache_that_is_half_on_the_disk` fails |
| 8 | https://github.com/out-dated/tinydroid-macos/actions/runs/53084822046 | ~16 macOS min | Diagnostic run: `host/src/mac/fs.rs::names()` passed null `basep` to `getdirentries64` (EFAULT) and returned empty; fixed to pass a valid pointer |
| 9 | https://github.com/out-dated/tinydroid-macos/actions/runs/53086561160 | ~16 macOS min | Host unit tests: 24/24 pass. Core unit tests: JIT tests pass until `a64::jit::test::faults` crashes with SIGBUS (`SIGBUS` not caught in core test harness); added catch(10) on macOS |
| 10 | https://github.com/out-dated/tinydroid-macos/actions/runs/53088544939 | ~13 macOS min | Host 24/24 pass; core 239 pass, 4 `little_room` fail (`Fault(0)` instead of `Fault(edge)`); fixed `siginfo_t` layout in mac code.rs (`si_addr` offset 24) |
| 11 | (before 53105265945) | — | Milestone 1-4 tests on the Mac; native window/sound/GL code in repo |
| 12 | https://github.com/out-dated/tinydroid-macos/actions/runs/53105265945 | ~12 macOS min | Success: host 24/24, core 243/243; artifact packaged |
| 13 | https://github.com/out-dated/tinydroid-macos/actions/runs/53108190301 | ~12 macOS min | Success; `--gl gpu` + `tests/macgl.apk` green screen verified on the Mac (Intel HD Graphics 5000, OpenGL 4.1) |
| 14 | https://github.com/out-dated/tinydroid-macos/actions/runs/53110819251 | ~12 macOS min | First attempt failed on a GitHub artifact-download network timeout; rerun success. Fix: mac `page::drop`/`page::there` use raw syscalls, so cold's own `madvise`/`mincore` no longer hit the interposed hooks and re-enter `hold()`. Default window with packing on stays alive and shows the home screen |
| 15 | https://github.com/out-dated/tinydroid-macos/actions/runs/53119900365 | ~10 macOS min | Failed to compile: ObjC calls in `Window::turned` needed an `unsafe` block |
| 16 | https://github.com/out-dated/tinydroid-macos/actions/runs/53121260109 | ~12 macOS min | Success: window fast frame path (whole-band memcpy, `CALayer` contents presentation, no synchronous `display`). Windowed video ~22-31 fps (was ~14); headless video 30 fps. Payback 2 shows the Google Play services error dialog after its intro video; blocked on missing GMS (documented limitation) |

## Local tests (run 16 binary; no CI run)

- Payback 2 GMS dialog dismissed by a touch at the OK button (bbox 919,428-954,447) using a WebSocket client on `--serve 8099` (test tool kept outside the repo). After OK the log shows the game engine running (libpayback2.so, OpenGL calls) at ~40-55 fps in serve mode; frames after OK are black because the game needs a native window EGL surface. Native window tests were not usable while another app was fullscreen on the Mac.
