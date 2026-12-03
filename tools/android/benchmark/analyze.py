"""Raw monotonic windows, not differences between unrelated cumulative reports."""
import collections
import json
import math
import re
from pathlib import Path
import statistics

TERMINALS = {'compute_failed', 'scheduler_no_room', 'slot_expired_ready_at_poll',
             'slot_expired_gpu_pending', 'egl_generated', 'egl_generated_failed',
             'hidden_generated', 'cadence_cancelled', 'stream_stop'}


def report_context(folder):
    """Parse complete text reports too; keep their cumulative lifetime explicit."""
    folder=Path(folder)
    text=(folder/'report.txt').read_text(encoding='utf-8',errors='replace') if (folder/'report.txt').exists() else ''
    log=(folder/'logcat.txt').read_text(encoding='utf-8',errors='replace') if (folder/'logcat.txt').exists() else ''
    numbers=lambda line:{k:float(v) if '.' in v else int(v) for k,v in re.findall(r'([A-Za-z0-9_]+)=(-?\d+(?:\.\d+)?)',line)}
    video=[numbers(line) for line in (text+'\n'+log).splitlines() if 'video dec=' in line]
    headers=[line.strip() for line in text.splitlines() if any(key in line for key in ('profiling_enabled=','effective_profile=','stable_source_clock=','reader_handoff=','hybrid_retirement='))]
    errors=[line.strip() for line in log.splitlines() if re.search(r'FATAL EXCEPTION|framegen:.*(?:failed|error)|OpenGL error|EGL.*(?:failed|error)',line,re.I)]
    return dict(native_configuration_lines=list(dict.fromkeys(headers)),
                session_max_decoder_errors=max((v.get('errors',0) for v in video),default=None),
                last_video_diagnostic=video[-1] if video else None, error_lines=errors,
                note='Text video counters are cumulative session diagnostics, never a subtraction from sliding-window FPS or another epoch')


def percentile(values, p):
    values = sorted(values)
    return values[max(0, math.ceil(len(values) * p / 100) - 1)] if values else None


def distribution(values):
    values = [v for v in values if isinstance(v, (int, float)) and math.isfinite(v)]
    return dict(n=len(values), mean=statistics.mean(values) if values else None,
                median=statistics.median(values) if values else None,
                **{f'p{p}': percentile(values, p) for p in (1, 5, 10, 90, 95, 99)},
                min=min(values) if values else None, max=max(values) if values else None)


def counters(events, kind):
    out = collections.Counter()
    for k, at, source, key, value in events:
        if k == kind:
            out[key] += value
    return dict(sorted(out.items()))


def lifecycle(events, start, end):
    before, during, pending = set(), [], set()
    for kind, at, source, key, value in events:
        if kind != 0:
            continue
        if at >= end:
            break
        if at >= start:
            during.append((kind, at, source, key, value))
        if key == 'planned':
            pending.add(source)
        elif key in TERMINALS:
            pending.discard(source)
        if at < start:
            before = pending.copy()
    counts = counters(during, 0)
    terminal_events=sum(e[4] for e in during if e[3] in TERMINALS)
    cohort = {e[2] for e in during if e[3] == 'planned'}
    outcomes = collections.Counter()
    for kind, at, source, key, value in events:
        if kind == 0 and source in cohort and key in TERMINALS:
            outcomes[key] += value
            cohort.discard(source)
    return dict(counts=counts, pending_start=len(before), pending_end=len(pending),
                source_linked_terminal_events=terminal_events, window_balance_ok=counts.get('planned', 0) + len(before) == terminal_events + len(pending),
                planned_cohort_outcomes=dict(outcomes), planned_cohort_pending=len(cohort))


def codec_balance(events):
    c = counters(events, 1)
    n = lambda key: c.get(key, 0)
    route = n('decoded') - n('hidden') - n('render_start')
    release = n('render_start') - n('rendered_ok') - n('render_failed')
    retained = n('acquired') - sum(n(k) for k in ('processed', 'superseded', 'stopped_unprocessed', 'import_failed'))
    handles = n('acquire_handles_received') - n('acquired') - n('stopped_before_acquire_ready') - n('acquire_fence_failed') if 'acquire_handles_received' in c else None
    return dict(counts=c, route_pending=route, release_pending=release,
                reader_retained=retained, acquire_handle_pending=handles,
                nonnegative_balance=all(v >= 0 for v in (route, release, retained, handles) if v is not None))


def analyze(folder, start=None, end=None):
    folder = Path(folder)
    load = lambda name: json.loads((folder / name).read_text(encoding='utf-8-sig'))
    meta, native, stats, telemetry = (load(n) for n in ('meta.json', 'native.json', 'stats.json', 'telemetry.json'))
    start = meta['measurement_start_ns'] if start is None else start
    end = meta['measurement_end_ns'] if end is None else end
    if not 0 < start < end:
        return dict(meta=meta, valid=False, error='No completed measurement window')
    events = sorted(native.get('events', []), key=lambda e: e[1])
    window = [e for e in events if start <= e[1] < end]
    # Never include a callback interval straddling warmup or stop.
    samples = [s for s in stats if start <= s['interval_start_ns'] < s['at_ns'] <= end]
    metrics = {}
    for key in ('fps_presented', 'fps_generated', 'fps_net', 'decode_ms', 'assembly_ms', 'glass_ms', 'mbps', 'rtt_ms', 'loss_pct'):
        good = [s for s in samples if isinstance(s.get(key), (int, float)) and math.isfinite(s[key])]
        d = distribution([s[key] for s in good])
        weight = sum(s['at_ns'] - s['interval_start_ns'] for s in good)
        d['weighted_mean'] = sum(s[key] * (s['at_ns'] - s['interval_start_ns']) for s in good) / weight if weight else None
        metrics[key] = d
    shown = [p for p in native.get('presentations', []) if p[6] and start <= p[5] < end]
    times = sorted({p[5] for p in shown})
    gaps = [(b-a)/1e6 for a, b in zip(times, times[1:])]
    gap = distribution(gaps)
    for ms in (16.67, 33.33):
        gap[f'share_{ms:.2f}ms'] = sum(abs(v-ms) <= 1.0 for v in gaps)/len(gaps) if gaps else None
    actual = dict(available=bool(shown), unique_presentations=len(times), timestamped_buffers=len(shown),
                  duplicate_display_timestamps=len(shown)-len(times),
                  real_buffers=sum(not p[3] for p in shown), generated_buffers=sum(p[3] for p in shown),
                  unique_display_fps=len(times)/((end-start)/1e9) if shown else None,
                  gap_ms=gap, note='EGL submissions are separate lifecycle counts; 1 ms bin tolerance')
    tel = [t for t in telemetry if start <= t['at_ns'] < end]
    thermal = {}
    for key in ('battery_temperature_c', 'battery_level', 'plugged', 'battery_status', 'thermal_status', 'pss_kb', 'display_hz'):
        vals = [t[key] for t in tel if isinstance(t.get(key), (int, float))]
        thermal[key] = dict(distribution(vals), first=vals[0] if vals else None, last=vals[-1] if vals else None)
    thermal['cpu_pct_one_core'] = distribution([(b['cpu_time_ms']-a['cpu_time_ms'])/((b['at_ns']-a['at_ns'])/1e6)*100 for a,b in zip(tel,tel[1:])])
    context=report_context(folder)
    watch=json.loads((folder/'host-error-watch.json').read_text(encoding='utf-8')) if (folder/'host-error-watch.json').exists() else {}
    valid = meta.get('phase') == 'done' and meta.get('configuration_restored') and bool(samples) and not native.get('fatal') and not native.get('event_overflow') and not native.get('display_overflow') and not watch.get('reason') and (context['session_max_decoder_errors'] or 0)<3
    return dict(meta=meta, valid=bool(valid), window=dict(start_ns=start, end_ns=end, seconds=(end-start)/1e9,
                stats_seconds=sum(s['at_ns']-s['interval_start_ns'] for s in samples)/1e9, stats_samples=len(samples)),
                metrics=metrics, compositor=actual, lifecycle=lifecycle(events,start,end),
                codec_window_counts=counters(window,1), codec_at_start=codec_balance([e for e in events if e[1]<start]),
                codec_at_end=codec_balance([e for e in events if e[1]<end]), codec_after_stop=codec_balance(events),
                acquire_wait_us=distribution([e[4] for e in window if e[0]==2 and e[3]=='acquire_wait_us']),
                telemetry=thermal, text_report=context, host_error_watch=watch,
                capture={k:v for k,v in native.items() if k not in ('events','presentations')})


def compare(root, baseline=None):
    root = Path(root)
    runs = []
    for meta in sorted(root.glob('*/meta.json')):
        row = analyze(meta.parent)
        if row.get('window',{}).get('seconds',0)>=900:
            start=row['window']['start_ns'];end=row['window']['end_ns']
            row['long_windows']={}
            for label,a,b in [('first_minute',start,start+60_000_000_000),('last_minute',end-60_000_000_000,end)]:
                part=analyze(meta.parent,a,b)
                row['long_windows'][label]={k:part[k] for k in ('window','metrics','compositor','telemetry','lifecycle')}
        (meta.parent/'analysis.json').write_text(json.dumps(row,indent=2),encoding='utf-8')
        runs.append(row)
    groups = collections.defaultdict(list)
    for r in runs:
        if r['valid']:
            groups[r['meta']['name'].rsplit('_r',1)[0]].append(r)
    summary = {}
    for name, rows in groups.items():
        summary[name] = dict(repeats=len(rows), fps=distribution([r['metrics']['fps_presented']['weighted_mean'] for r in rows]),
                             generated_fps=distribution([r['metrics']['fps_generated']['weighted_mean'] for r in rows]),
                             display_gap_p90_ms=distribution([r['compositor']['gap_ms']['p90'] for r in rows]))
    output = dict(schema=1, runs=runs, variants=summary,
                  methods='Raw CLOCK_MONOTONIC windows; weighted callback FPS; nearest-rank percentiles. Low FPS percentiles describe engine callback windows, not per-frame latency. Three repetitions are descriptive, not a population confidence interval.')
    refs={r['meta']['name'].rsplit('_r',1)[1]:r for r in runs if r['valid'] and r['meta']['name'].startswith('ref_r')}
    output['paired_reference_deltas']={}
    for name,rows in groups.items():
        if name=='ref':continue
        pairs=[]
        for r in rows:
            rep=r['meta']['name'].rsplit('_r',1)[-1];ref=refs.get(rep)
            if not ref:continue
            gap=r['compositor']['gap_ms'];refgap=ref['compositor']['gap_ms']
            pairs.append(dict(repetition=rep,output_fps=r['metrics']['fps_presented']['weighted_mean']-ref['metrics']['fps_presented']['weighted_mean'],
                actual_display_fps=r['compositor']['unique_display_fps']-ref['compositor']['unique_display_fps'] if r['compositor']['available'] and ref['compositor']['available'] else None,
                gap_p99_ms=gap['p99']-refgap['p99'] if gap['p99'] is not None and refgap['p99'] is not None else None))
        output['paired_reference_deltas'][name]=pairs
    if baseline:
        prior=json.loads(Path(baseline).read_text(encoding='utf-8-sig'))
        output['baseline_comparison']=dict(file=str(Path(baseline).resolve()),
            note='Check scene, camera, codec, input and thermal conditions before attributing cross-session differences to code.',
            output_fps_delta={name:stats['fps']['mean']-prior['variants'][name]['fps']['mean'] for name,stats in summary.items() if name in prior['variants']})
    (root/'comparison.json').write_text(json.dumps(output,indent=2),encoding='utf-8')
    lines=['| Run | Valid | Output FPS | Generated FPS | Gap p90/p95/p99 ms | 16.67 / 33.33 ms | Battery C |',
           '|---|---|---:|---:|---|---|---|']
    fmt=lambda v: 'unavailable' if v is None else f'{v:.2f}'
    for r in runs:
        m=r['meta']
        if not r.get('metrics'):
            lines.append(f"| {m['name']} | false | unavailable | unavailable | unavailable | unavailable | unavailable |")
            continue
        gap=r['compositor']['gap_ms'];t=r['telemetry']['battery_temperature_c']
        lines.append(f"| {m['name']} | {r['valid']} | {fmt(r['metrics']['fps_presented']['weighted_mean'])} | {fmt(r['metrics']['fps_generated']['weighted_mean'])} | {' / '.join(fmt(gap[k]) for k in ('p90','p95','p99'))} | {fmt((gap['share_16.67ms'] or 0)*100)}% / {fmt((gap['share_33.33ms'] or 0)*100)}% | {fmt(t['first'])} → {fmt(t['last'])} |")
    (root/'comparison.md').write_text('\n'.join(lines)+'\n',encoding='utf-8')
    return output
