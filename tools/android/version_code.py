"""Repository-wide, serialized, durable versionCode allocator. Never uses run_number."""
import json, os, re, time, urllib.request, urllib.error
def api(route, method='GET', data=None):
    req = urllib.request.Request('https://api.github.com/repos/' + os.environ['GITHUB_REPOSITORY'] + route, method=method,
        data=None if data is None else json.dumps(data).encode(),
        headers={'Authorization': 'Bearer ' + os.environ['GH_TOKEN'],
                 'Accept': 'application/vnd.github+json', 'User-Agent': 'couchjet-version',
                 'Content-Type': 'application/json'})
    try:
        with urllib.request.urlopen(req) as r: return json.load(r)
    except urllib.error.HTTPError as e:
        if e.code == 404 and method == 'GET': return None
        try: reason = json.loads(e.read()).get('message', 'unknown API failure')
        except Exception: reason = 'unknown API failure'
        raise RuntimeError(f'version allocator HTTP {e.code}: {reason}') from None
def next_version(now, last):
    code = max(now - 1577836800, last + 1)
    if not 1 <= code <= 2100000000: raise RuntimeError('Android versionCode exhausted')
    return code

def main():
    ref = api('/git/ref/tags/android-version-counter')
    parent = ref['object']['sha'] if ref else os.environ['GITHUB_SHA']
    commit = api('/git/commits/' + parent)
    source = os.environ['GITHUB_SHA']
    current = commit if parent == source else api('/git/commits/' + source)
    last = 0
    if ref:
        match = re.fullmatch(r'Couchjet Android versionCode (\d+)', commit['message'])
        if not match: raise RuntimeError('Unexpected counter tag contents; refusing overwrite')
        last = int(match[1])
    code = next_version(int(time.time()), last)
    new = api('/git/commits', 'POST', {'message': f'Couchjet Android versionCode {code}',
        # Keep workflow files identical to this trusted source commit. The previous
        # counter remains a parent, so the single ref still advances without force.
        'tree': current['tree']['sha'], 'parents': list(dict.fromkeys([source, parent]))})
    if ref: api('/git/refs/tags/android-version-counter', 'PATCH', {'sha': new['sha'], 'force': False})
    else: api('/git/refs', 'POST', {'ref': 'refs/tags/android-version-counter', 'sha': new['sha']})
    with open(os.environ['GITHUB_ENV'], 'a') as f: f.write(f'ANDROID_VERSION_CODE={code}\n')
    print(f'Allocated permanent Android versionCode {code}')

if __name__ == '__main__': main()
