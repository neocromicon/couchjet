"""Fail closed: benchmark provider is permission protected and build opt-in is explicit."""
import argparse
from pathlib import Path
import xml.etree.ElementTree as ET
p=argparse.ArgumentParser();p.add_argument('--enabled',choices=['true','false'],required=True);a=p.parse_args()
root=Path('apps/android/app')
android='{http://schemas.android.com/apk/res/android}'
manifest=ET.parse(root/'src/main/AndroidManifest.xml')
provider=next(x for x in manifest.findall('.//provider') if x.get(android+'name')=='.BenchmarkProvider')
assert provider.get(android+'permission')=='android.permission.DUMP'
assert provider.get(android+'enabled')=='@bool/benchmark_available'
assert provider.get(android+'grantUriPermissions')=='false'
resources=list((root/'build/generated/res').rglob('gradleResValues.xml'))
matched=[]
for file in resources:
 if 'release' not in str(file).lower():continue
 for item in ET.parse(file).findall('.//bool'):
  if item.get('name')=='benchmark_available':matched.append(item.text)
assert matched and set(matched)=={a.enabled}, f'Unexpected generated release benchmark flag: {matched}'
print('Verified protected provider; benchmark release resource flag='+a.enabled)
