"""Dispatch the trusted signed benchmark workflow, verify success, fetch its pinned artifact.

Uses GH_TOKEN or the existing Git Credential Manager entry in memory only. Tokens and
temporary artifact URLs are never printed or written. Redirects drop Authorization.
"""
import argparse
import datetime
import hashlib
import json
import os
from pathlib import Path
import subprocess
import time
import urllib.request
import urllib.parse
import urllib.error
import zipfile

REPO='neocromicon/couchjet'
API=f'https://api.github.com/repos/{REPO}'


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self,*args,**kwargs):return None


def build(ref,output):
    token=os.environ.get('GH_TOKEN') or os.environ.get('GITHUB_TOKEN')
    if not token:
        raw=subprocess.run(['git','credential','fill'],input='protocol=https\nhost=github.com\n\n',text=True,capture_output=True,check=True,
                           env=dict(os.environ,GIT_TERMINAL_PROMPT='0',GCM_INTERACTIVE='never')).stdout
        token=next(line[9:] for line in raw.splitlines() if line.startswith('password='))
    def api(path,body=None,binary=False):
        req=urllib.request.Request(API+path,data=json.dumps(body).encode() if body is not None else None,
            headers={'Authorization':'Bearer '+token,'Accept':'application/vnd.github+json','Content-Type':'application/json','User-Agent':'Couchjet-hardware-benchmark'})
        try:
            response=urllib.request.build_opener(NoRedirect).open(req,timeout=60)
        except urllib.error.HTTPError as e:
            if e.code not in (301,302,303,307,308):raise RuntimeError('GitHub API HTTP '+str(e.code)) from None
            location=e.headers['Location']
            if not location.startswith('https://'):raise RuntimeError('Unsafe artifact redirect')
            # Fresh request contains no repository credentials on the storage host.
            response=urllib.request.urlopen(location,timeout=120)
        with response:
            raw=response.read()
            return raw if binary else json.loads(raw) if raw else None
    commit=api('/commits/'+urllib.parse.quote(ref,safe=''))['sha']
    started=datetime.datetime.now(datetime.timezone.utc)
    api('/actions/workflows/android-build.yml/dispatches',dict(ref=ref,inputs=dict(benchmark=True)))
    print('Signed benchmark build requested for '+commit,flush=True)
    deadline=time.monotonic()+2400;run=None
    while time.monotonic()<deadline:
        runs=api('/actions/workflows/android-build.yml/runs?event=workflow_dispatch&head_sha='+commit)['workflow_runs']
        matching=[r for r in runs if datetime.datetime.fromisoformat(r['created_at'].replace('Z','+00:00'))>=started-datetime.timedelta(seconds=5)]
        if matching:
            run=max(matching,key=lambda r:r['id'])
            if run['status']=='completed':break
        time.sleep(20)
    if not run or run['conclusion']!='success':raise RuntimeError('Build failed or timed out; inspect GitHub Actions')
    jobs=api(f"/actions/runs/{run['id']}/jobs")['jobs']
    steps={s['name']:s['conclusion'] for j in jobs if j['name']=='build' for s in j['steps']}
    for required in ('Verify ordinary release disables benchmark entry point','Verify benchmark manifest setting','Verify APK certificate, application ID and version'):
        if steps.get(required)!='success':raise RuntimeError('Required signature/manifest verification missing')
    artifact=next(a for a in api(f"/actions/runs/{run['id']}/artifacts")['artifacts'] if a['name']=='Couchjet-Android-ARM64')
    raw=api(f"/actions/artifacts/{artifact['id']}/zip",binary=True)
    digest='sha256:'+hashlib.sha256(raw).hexdigest()
    if digest!=artifact['digest']:raise RuntimeError('GitHub artifact digest mismatch')
    output.mkdir(parents=True,exist_ok=True)
    archive=output/'benchmark-apk.zip';archive.write_bytes(raw)
    with zipfile.ZipFile(archive) as z:
        member=next(n for n in z.namelist() if n.endswith('app-release.apk'))
        apk=z.read(member)
    (output/'Couchjet-Benchmark-ARM64.apk').write_bytes(apk)
    proof=dict(commit=commit,run_id=run['id'],run_url=run['html_url'],artifact_id=artifact['id'],artifact_digest=digest,
               apk_sha256=hashlib.sha256(apk).hexdigest(),required_checks=steps,
               certificate_sha256=(Path(__file__).resolve().parents[3]/'apps/android/release-cert.sha256').read_text().strip())
    (output/'build-proof.json').write_text(json.dumps(proof,indent=2),encoding='utf-8')
    print(json.dumps(proof,indent=2))


if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('--ref',required=True);p.add_argument('--output',type=Path,required=True)
    a=p.parse_args();build(a.ref,a.output.resolve())
