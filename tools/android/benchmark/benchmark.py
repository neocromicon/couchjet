"""Windows/ADB runner. No uninstall, data clearing, registration or PS5 button events."""
import argparse
import base64
import datetime
import hashlib
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import sys
import threading
import time
from analyze import analyze, compare

PACKAGE='dev.couchjet.android'
URI=f'content://{PACKAGE}.benchmark'
CASES=dict(ref={},t4=dict(reader=True),t5=dict(clock=True),t6=dict(reader=True,clock=True),t7=dict(fences=True,hybrid=True))
FILES=dict(meta='meta.json',native='native.json',stats='stats.json',telemetry='telemetry.json',report='report.txt',logcat='logcat.txt',start='start.txt',end='end.txt')


def write_json(path, value):
    path=Path(path); path.parent.mkdir(parents=True,exist_ok=True)
    temp=path.with_suffix(path.suffix+'.tmp')
    temp.write_text(json.dumps(value,indent=2),encoding='utf-8');temp.replace(path)


def find_adb(explicit=None):
    if explicit:return explicit
    found=shutil.which('adb')
    if found:return found
    local=Path(os.environ.get('LOCALAPPDATA',''))
    found=list((local/'Microsoft/WinGet/Packages').glob('Google.PlatformTools_*/platform-tools/adb.exe'))
    if found:return str(found[0])
    raise RuntimeError('ADB not found; pass --adb with its absolute path')


class Device:
    def __init__(self, adb=None, serial=None):
        self.adb=find_adb(adb)
        out=subprocess.run([self.adb,'devices'],capture_output=True,check=True,text=True,timeout=15).stdout
        available=[s.split()[0] for s in out.splitlines()[1:] if len(s.split())>=2 and s.split()[1]=='device']
        if serial and serial not in available:raise RuntimeError('Requested device is not authorized/connected')
        if not serial and len(available)!=1:raise RuntimeError('Exactly one authorized device required, or pass --serial')
        self.serial=serial or available[0]
    def run(self,*args,raw=False,timeout=20,check=True):
        p=subprocess.run([self.adb,'-s',self.serial,*args],capture_output=True,timeout=timeout)
        if check and p.returncode:raise RuntimeError('ADB operation failed: '+p.stderr.decode(errors='replace')[:400])
        return p.stdout if raw else p.stdout.decode(errors='replace')
    def rpc(self,method,value=None):
        arg=base64.b64encode(json.dumps(value or {},allow_nan=False).encode()).decode()
        out=self.run('shell','content','call','--uri',URI,'--method',method,'--arg',arg)
        if 'json=' not in out:raise RuntimeError('Benchmark RPC unavailable: '+out[:500])
        data=json.JSONDecoder().raw_decode(out.split('json=',1)[1])[0]
        if data.get('error'):raise RuntimeError('Benchmark command failed: '+data['error'])
        return data
    def download(self,run_id,folder):
        for kind,name in FILES.items():
            value=self.run('exec-out','content','read','--uri',f'{URI}/{run_id}/{kind}',raw=True,timeout=90)
            if kind not in ('start',) and not value:raise RuntimeError('Missing export '+kind)
            (folder/name).write_bytes(value)
        return json.loads((folder/'meta.json').read_text(encoding='utf-8'))
    def telemetry(self):
        # A few read-only sysfs reads every 15 seconds; inaccessible nodes are explicit.
        script='for f in /sys/devices/system/cpu/cpu*/cpufreq/scaling_cur_freq /sys/class/devfreq/*/cur_freq /sys/class/thermal/thermal_zone*/temp; do if [ -r "$f" ]; then v=$(cat "$f" 2>/dev/null); printf "%s=%s\\n" "$f" "$v"; fi; done'
        out=self.run('shell',script,check=False).strip()
        thermal=self.run('shell','dumpsys','thermalservice',check=False).strip()
        values=dict(line.strip().split('=',1) for line in out.splitlines() if '=' in line)
        cpu={k:v for k,v in values.items() if '/cpufreq/' in k and v}
        gpu={k:v for k,v in values.items() if '/devfreq/' in k and any(n in k.lower() for n in ('gpu','mali','g3d')) and v}
        return dict(host_utc=datetime.datetime.now(datetime.timezone.utc).isoformat(),cpu_gpu_frequencies_temperatures=out or 'unavailable',
                    cpu_frequency_khz=cpu or 'unavailable',gpu_frequency_hz=gpu or 'unavailable',
                    thermal_service=thermal or 'unavailable',note='Thermal HAL values are cached sensor observations, not necessarily fresh die measurements')


class ErrorWatch:
    """Independent ADB fallback for decoder input errors outside the framegen thread.

    Inspect numeric diagnostics only; never persist the unredacted input stream.
    """
    def __init__(self,d):
        pid=d.run('shell','pidof',PACKAGE).strip()
        if not pid.isdigit():raise RuntimeError('App process unavailable')
        self.reason=None;self.max_decoder_errors=0
        self.process=subprocess.Popen([d.adb,'-s',d.serial,'logcat','--pid='+pid,'-v','brief','-T','1'],stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,text=True,encoding='utf-8',errors='replace')
        self.thread=threading.Thread(target=self.read,daemon=True);self.thread.start()
    def read(self):
        for line in self.process.stdout:
            m=re.search(r'video dec=\d+ .*? errors=(\d+)',line)
            if m:
                self.max_decoder_errors=max(self.max_decoder_errors,int(m[1]))
                if int(m[1])>=3:self.reason='repeated_decoder_errors'
            if 'FATAL EXCEPTION' in line:self.reason='app_crash'
    def stop(self):
        self.process.terminate()
        try:self.process.wait(timeout=3)
        except subprocess.TimeoutExpired:self.process.kill();self.process.wait(timeout=3)
        self.thread.join(timeout=1)


def validate(meta,spec,report):
    if not meta.get('stream_ended'):raise RuntimeError('Final stream end not confirmed')
    c=meta['configuration']
    expected=dict(profile=spec['profile'],profile_id=6 if spec['profile']=='AdaptiveSelect' else c['profile_id'],height=1080,fps_requested=30,quality='Sharp',hdr=False,smoother=True,features=15,debug='Off',detector=True,fusion=False,auto_load=False,profiling=False,invasive=False)
    expected.update({k:spec[k] for k in ('reader','clock','fences','hybrid')})
    for key,v in expected.items():
        if c.get(key)!=v:raise RuntimeError(f'Exported configuration mismatch for {key}')
    if abs(c['consistency']-1.5)>1e-5 or abs(c['residual']-.12)>1e-5:raise RuntimeError('Threshold mismatch')
    if spec['profile']=='AdaptiveSelect' and 'effective_profile=6' not in report:raise RuntimeError('Native effective profile not verified')
    flags=dict(stable_source_clock=spec['clock'],reader_handoff=spec['reader'],hybrid_retirement=spec['hybrid'],experimental_fences=spec['fences'],
               detector_reduction=True,fused_mobile_refinement=False,invasive_cpu_stage_measurements=False,profiling_enabled=False,auto_load=False)
    for key,value in flags.items():
        if f'{key}={str(value).lower()}' not in report:raise RuntimeError('Native configuration mismatch: '+key)
    if 'features=15' not in report or 'debug=0' not in report:raise RuntimeError('Native feature/debug mismatch')
    if meta['original_configuration_sha256']!=meta['restored_configuration_sha256'] or not meta['configuration_restored']:raise RuntimeError('Original settings were not restored')


def validate_requested(state,spec):
    c=state.get('configuration')
    if not c:raise RuntimeError('Build does not expose requested benchmark configuration')
    for key in ('profile','reader','clock','fences','hybrid'):
        if c.get(key)!=spec[key]:raise RuntimeError('Preflight configuration mismatch: '+key)
    if c['height']!=1080 or c['fps_requested']!=30 or c['quality']!='Sharp' or c['hdr'] or not c['smoother']:
        raise RuntimeError('Preflight picture settings mismatch')


def run_one(d,root,spec):
    result=d.rpc('start',spec);run_id=result['run_id'];folder=root/run_id;folder.mkdir()
    write_json(folder/'requested.json',spec)
    began=time.monotonic();last_heartbeat=0;last_tel=0;previewed=False;host_tel=[];last_phase=None;watch=None
    try:
        validate_requested(result,spec)
        watch=ErrorWatch(d)
        while time.monotonic()-began < spec['warm_seconds']+spec['seconds']+200:
            if watch.reason:raise RuntimeError(watch.reason)
            now=time.monotonic()
            if now-last_heartbeat>=4:
                result=d.rpc('heartbeat');last_heartbeat=now
            else:result=d.rpc('status')
            if result['run_id']!=run_id:raise RuntimeError('App restarted or run ownership changed')
            phase=result['phase']
            write_json(root/'progress.json',dict(result,folder=str(folder.resolve()),elapsed_seconds=round(now-began,1)))
            if phase!=last_phase:
                print(spec['name']+': '+phase,flush=True);last_phase=phase
            if phase=='awaiting_scene' and not previewed:
                # The operator/Codex checks the actual streamed picture before any motion.
                (folder/'preview.png').write_bytes(d.run('exec-out','screencap','-p',raw=True))
                write_json(root/'scene-gate.json',dict(run_id=run_id,preview=str((folder/'preview.png').resolve()),approve_command=f'python tools/android/benchmark/benchmark.py approve --output "{root.resolve()}" --run-id {run_id}'))
                previewed=True
            approval=root/'approved-scene.json'
            if phase=='awaiting_scene' and approval.exists():
                gate=json.loads(approval.read_text(encoding='utf-8'))
                if gate.get('run_id')==run_id:
                    approval.unlink();result=d.rpc('begin');phase=result['phase']
            if result['finished']:
                meta=d.download(run_id,folder)
                write_json(folder/'host-telemetry.json',host_tel)
                validate(meta,spec,(folder/'report.txt').read_text(encoding='utf-8'))
                row=analyze(folder);write_json(folder/'analysis.json',row)
                if meta['phase']!='done':raise RuntimeError('Run aborted: '+str(meta.get('reason')))
                if not row['valid']:raise RuntimeError('Measurement invalid')
                return row
            if now-last_tel>=15:
                host_tel.append(d.telemetry());last_tel=now
            time.sleep(2)
        raise RuntimeError('Finite host run limit exceeded')
    except BaseException:
        try:
            d.rpc('abort')
            for _ in range(20):
                state=d.rpc('status')
                if state['finished']:
                    d.download(run_id,folder);break
                time.sleep(1)
        except Exception as e:
            write_json(folder/'recovery-needed.json',dict(error=type(e).__name__,instruction='Reconnect ADB, reopen app to recover saved configuration, then run restore. Never uninstall or clear data.'))
        raise
    finally:
        if watch:
            watch.stop()
            write_json(folder/'host-error-watch.json',dict(max_decoder_errors=watch.max_decoder_errors,reason=watch.reason,raw_log_persisted=False))


def spec_for(a,name):
    c=dict(CASES[a.case])
    for key in ('reader','clock','fences','hybrid'):
        c[key]=getattr(a,key) if getattr(a,key) is not None else c.get(key,False)
    return dict(c,name=name,profile=a.profile,warm_seconds=a.warm,seconds=a.seconds,stick_x=a.stick_x)


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--adb');p.add_argument('--serial')
    sub=p.add_subparsers(dest='command',required=True)
    for command in ('status','restore','abort'):sub.add_parser(command)
    q=sub.add_parser('install');q.add_argument('apk');q.add_argument('--sha256',required=True)
    for command in ('single','matrix'):
        q=sub.add_parser(command);q.add_argument('--output',type=Path,required=True)
        q.add_argument('--scene-ready',action='store_true',required=True,help='Exclusive PS5 game scene confirmed by user')
        q.add_argument('--case',choices=CASES,default='ref');q.add_argument('--profile',default='AdaptiveSelect');q.add_argument('--label')
        q.add_argument('--warm',type=int,default=30);q.add_argument('--seconds',type=int,default=60)
        q.add_argument('--stick-x',type=float,default=.5);q.add_argument('--repeats',type=int,default=3 if command=='matrix' else 1)
        q.add_argument('--cooldown',type=int,default=16)
        for key in ('reader','clock','fences','hybrid'):q.add_argument('--'+key,action=argparse.BooleanOptionalAction,default=None)
    q=sub.add_parser('approve');q.add_argument('--output',type=Path,required=True);q.add_argument('--run-id',required=True)
    q=sub.add_parser('analyze');q.add_argument('--output',type=Path,required=True);q.add_argument('--baseline',type=Path)
    a=p.parse_args()
    if a.command=='approve':
        gate=json.loads((a.output/'scene-gate.json').read_text(encoding='utf-8'))
        if gate['run_id']!=a.run_id:raise RuntimeError('Stale scene approval')
        write_json(a.output/'approved-scene.json',dict(run_id=a.run_id));return
    if a.command=='analyze':
        result=compare(a.output,a.baseline);print(json.dumps(result['variants'],indent=2));return
    d=Device(a.adb,a.serial)
    if a.command in ('status','restore','abort'):
        print(json.dumps(d.rpc(a.command),indent=2));return
    if a.command=='install':
        def installed():
            text=d.run('shell','dumpsys','package',PACKAGE)
            return dict(version_code=int(re.search(r'versionCode=(\d+)',text)[1]),uid=int(re.search(r'(?:userId|appId)=(\d+)',text)[1]))
        before=installed()
        apk=Path(a.apk)
        if hashlib.sha256(apk.read_bytes()).hexdigest().lower()!=a.sha256.lower():raise RuntimeError('APK SHA-256 mismatch')
        # Android verifies installed-package certificate continuity and monotonic version.
        result=d.run('install','-r',str(apk.resolve()),timeout=180)
        if 'Success' not in result:raise RuntimeError('APK update failed')
        after=installed()
        if after['version_code']<=before['version_code'] or after['uid']!=before['uid']:raise RuntimeError('Update continuity/version verification failed')
        write_json(apk.with_suffix('.install.json'),dict(before=before,after=after,method='adb install -r',apk_sha256=a.sha256))
        print(json.dumps(dict(update='success',before=before,after=after)));return
    if not 1<=a.repeats<=10 or not 15<=a.cooldown<=300:raise RuntimeError('Invalid repeat/cooldown bounds')
    root=a.output.resolve();root.mkdir(parents=True,exist_ok=True)
    d.run('shell','am','start','-n',PACKAGE+'/.MainActivity')
    state=d.rpc('arm',dict(scene_ready=True))
    write_json(root/'session.json',dict(started_utc=datetime.datetime.now(datetime.timezone.utc).isoformat(),device_hash=hashlib.sha256(d.serial.encode()).hexdigest()[:12],build=state,argv=sys.argv[1:]))
    try:
        # Also respect the PS5 busy interval across separate CLI invocations.
        write_json(root/'progress.json',dict(phase='initial_cooldown',seconds=a.cooldown))
        time.sleep(a.cooldown)
        orders=[['ref','t4','t5','t6','t7'],['t5','t7','ref','t4','t6'],['t7','t6','t4','t5','ref']]
        for rep in range(a.repeats):
            order=orders[rep%len(orders)] if a.command=='matrix' else [a.case]
            for i,case in enumerate(order):
                a.case=case;spec=spec_for(a,f'{a.label or case}_r{rep+1}')
                run_one(d,root,spec);compare(root)
                if rep<a.repeats-1 or i<len(order)-1:
                    write_json(root/'progress.json',dict(phase='cooldown',seconds=a.cooldown))
                    time.sleep(a.cooldown)
    finally:
        try:
            state=d.rpc('status')
            if not state['finished']:
                d.rpc('abort')
                for _ in range(20):
                    if d.rpc('status')['finished']:break
                    time.sleep(1)
            write_json(root/'restore-status.json',d.rpc('disarm'))
        finally:compare(root)


if __name__=='__main__':
    try:main()
    except KeyboardInterrupt:print('Interrupted; abort/restore requested.',file=sys.stderr);sys.exit(130)
