# Android hardware benchmark

Run from the repository root on Windows with Python 3 and an authorized USB ADB device. No root is required. The existing app, its registration and signing key must be retained. Never uninstall, clear app data or re-pair to fix a benchmark problem.

## Before connecting

Ask the user once to put the PS5 in the test game at the camera location, without a menu, and reserve the console. Check other active sessions for ownership. Obtain permission before driving a console that someone else is using. The camera test sends only right-stick X through the normal `EngineStream.setController` pipeline: default +0.5, Y 0, left stick neutral, no buttons/triggers. A negative X reverses direction.

## Build and update

Push the source branch, then request the trusted workflow explicitly:

```powershell
python tools/android/benchmark/build.py --ref perf/android-benchmark-round4 --output C:\CouchjetResults\build
python tools/android/benchmark/benchmark.py install C:\CouchjetResults\build\Couchjet-Benchmark-ARM64.apk --sha256 <apk_sha256-from-build-proof.json>
```

The build helper uses the existing Git Credential Manager entry or `GH_TOKEN`, in memory. It dispatches `android-build.yml` with `benchmark=true`, waits at most 40 minutes, requires successful signature and manifest checks, verifies the GitHub ZIP digest and records the APK hash/source commit/run URL. Do not copy tokens into chat or files. The install helper uses only `adb install -r`, checks version increase and unchanged Android UID, and writes an installation record. Android enforces continuity with the already installed certificate; CI checks the pinned permanent certificate and global version counter.

Normal builds default to `couchjet.benchmarkEnabled=false`. The explicitly built benchmark variant enables a provider protected by `android.permission.DUMP`; every call and file read additionally checks the exact ADB shell UID 2000 and build flag. It has no network listener, console-address API, secret export, general command execution or button-injection interface. An ordinary third-party app cannot use it. CI checks the ordinary release's disabled resource before building the requested variant.

## Run

```powershell
python tools/android/benchmark/benchmark.py status
python tools/android/benchmark/benchmark.py single --scene-ready --case ref --output C:\CouchjetResults\reference
python tools/android/benchmark/benchmark.py matrix --scene-ready --repeats 3 --output C:\CouchjetResults\matrix
```

`--scene-ready` asserts the user's explicit scene/console reservation. It does not bypass the per-connection image check. Each run first connects with neutral controls and pauses at `awaiting_scene`. Inspect the file named in `scene-gate.json` (Codex can use `view_image`). Confirm that actual gameplay is visible, the camera location is appropriate, and no menu/overlay is waiting. Then run the exact matching command:

```powershell
python tools/android/benchmark/benchmark.py approve --output C:\CouchjetResults\matrix --run-id <current-run-id>
```

The runner keeps the lease alive during this gate. A stale approval cannot start another run. If the scene is wrong, abort and ask the user only for the necessary correction; do not send gameplay buttons to navigate menus. Check each reconnect, including repetitions. The 120-second gate is finite.

Each default run rotates for 30 seconds to warm the moving pipeline, then measures another 60 seconds with exactly the same analog input. It sends neutral for 200 ms, disconnects, drains pending presentation timestamps, exports final counters, and restores original picture/frame-generation preferences after every run. Arm-time settings are saved atomically in app-private storage, whitelisted, hashed before/after, and recovered on process restart, even in an ordinary build. Pairing keys and controller mappings are outside this whitelist.

The matrix runs `ref,t4,t5,t6,t7`; then `t5,t7,ref,t4,t6`; then `t7,t6,t4,t5,ref`, with at least 15 seconds between connections. Reference: all four experiments off. T4: reader. T5: source clock. T6: reader+clock. T7: fences+hybrid, reader/clock off. Profile stays AdaptiveSelect. The fixed baseline is Sharpest/1080p, H.265, 30 fps input, HDR off, smoother on, features 15, consistency 1.5, residual 0.12, detector reduction on; fusion/load adaptation/profiling/invasive timing/debug off.

Single-run overrides: `--profile AdaptiveSelect --reader --clock --fences --hybrid --warm 30 --seconds 60 --stick-x -0.5 --repeats 1`. Boolean flags also accept `--no-reader` etc. Hybrid requires fences. Measurement is bounded to 1–900 s, warmup 0–60 s and X to finite [-1,1]. For a justified long run use `--seconds 900`. Do not enable all experiments without evidence from the separate comparisons.

For unusual ADB installations pass `--adb <absolute-path>` before the subcommand. With multiple connected devices pass `--serial <serial>`; session output stores only its hash.

## Stop and recovery

```powershell
python tools/android/benchmark/benchmark.py abort
python tools/android/benchmark/benchmark.py restore
```

Ctrl+C requests abort, waits for neutral/disconnect/export and disarms. Loss of the host heartbeat expires controls after 15 seconds even if the host dies. The device watchdog also stops on connection loss, stalled video stats, critical thermal status, battery temperature >=45 C, repeated decoder/import/compute errors, capture overflow, format mismatch or local touch/controller/key interaction. Every run has independent finite bounds. A process/device failure can prevent transmitting a final neutral packet; disconnection and the PS5's normal input-silence handling remain the fallback. No software can deliver packets through a dead connection.

After reconnecting from a crash, reopen Couchjet so its saved settings recover, then use `restore` and check `armed=false` plus matching before/after hashes. Do not start another run while recovery is unresolved. Logs and raw snapshots are app-private and only readable through the protected shell provider. Host exports may contain the user's game screenshot; keep them local unless explicitly sharing them.

## Analyze and compare

```powershell
python tools/android/benchmark/benchmark.py analyze --output C:\CouchjetResults\matrix
python tools/android/benchmark/benchmark.py analyze --output C:\CouchjetResults\matrix --baseline C:\CouchjetResults\previous\comparison.json
python -m unittest discover -s tools/android/benchmark -p 'test_*.py'
```

Per run: requested/meta JSON, original/restored config hashes, source commit/version, controller values, raw engine stats, native source-linked events, raw EGL frame-ID presentation queries, app telemetry, ADB telemetry, start/end counters, redacted full report and app logcat. `analysis.json`, `comparison.json` and `comparison.md` contain machine-readable data and every repetition. The JSON also includes paired deltas against each repetition's reference, optional previous-session deltas, and first/last-minute windows for 900-second runs. `--label` names a single-case combination or long run without hiding its full configuration.

All native and app data use CLOCK_MONOTONIC/System.nanoTime. Only complete engine-stat intervals contained in the measurement window contribute to FPS; means are duration-weighted. Median and 1st/5th/10th percentiles describe raw callback-window FPS, not individual frame latency. Nearest-rank gap percentiles use every distinct valid **actual** display timestamp inside the same window. Duplicate display timestamps are counted separately, not as zero gaps or extra refreshes. The 16.67/33.33 ms bins use ±1 ms. Missing extension/timestamps are unavailable, never evidence of zero presentation. Lifecycle EGL counts are submissions, not actual display proof.

Lifecycle window balance includes pending work at both boundaries. Source-linked planned cohorts are followed through final stop to concrete terminal reasons. Codec counts use one captured epoch; start/end carry and post-stop balance are reported separately. An unresolved rendered-to-acquired observation is not automatically a lost decoder frame. Native counters include all discard reasons, reader supersession, gap rejection, luma cache and fence waits.

App telemetry samples every 10 s; ADB reads available sysfs and thermal-service observations every 15 s. PSS and process CPU time, battery temperature/charge/USB state, thermal status and actual display mode are included. CPU percent is relative to one core, so multithreaded work may exceed 100%. Inaccessible CPU/GPU sensors or clocks remain unavailable. Thermal-service values are cached HAL observations. USB charging can affect temperature; preserve the cable/charging/display conditions and compare rotated repetitions. Bounded diagnostic capture adds overhead shared by all cases, so manual results from a different build/motion are context only. For a 15-minute run also compare the first and last minute and memory/temperature slopes; exclude warmup and explain small-sample uncertainty. Subjective latency and interpolation quality still require the user.
