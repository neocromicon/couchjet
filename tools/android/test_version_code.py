import contextlib
import io
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
import version_code as allocator


class VersionCodeTest(unittest.TestCase):
    def test_clock_rollback_and_rerun_still_increase(self):
        self.assertEqual(601, allocator.next_version(1577836900, 600))
        self.assertEqual(602, allocator.next_version(1577836900, 601))

    def test_clock_jump_and_platform_limit(self):
        self.assertEqual(1000, allocator.next_version(1577837800, 600))
        with self.assertRaises(RuntimeError): allocator.next_version(1577837800, 2100000000)

    def allocate(self, existing=None, fail_update=False):
        calls = []
        def api(route, method='GET', data=None):
            calls.append((route, method, data))
            if route == '/git/ref/tags/android-version-counter':
                return {'object': {'sha': 'previous'}} if existing else None
            if method == 'GET': return {'message': existing or 'Source commit', 'tree': {'sha': 'current-tree' if route.endswith('/source') else 'old-tree'}}
            if method == 'POST' and route == '/git/commits': return {'sha': 'next'}
            if fail_update: raise RuntimeError('counter update refused')
            return {}
        with tempfile.TemporaryDirectory() as folder:
            output = Path(folder) / 'env'
            with patch.dict(os.environ, {'GITHUB_ENV': str(output), 'GITHUB_SHA': 'source'}), patch.object(allocator, 'api', api), patch.object(allocator.time, 'time', return_value=1577836900), contextlib.redirect_stdout(io.StringIO()):
                try: allocator.main()
                finally: self.output = output.read_text() if output.exists() else ''
        return calls

    def test_first_allocation_preserves_tree_and_creates_counter(self):
        calls = self.allocate()
        self.assertEqual({'message': 'Couchjet Android versionCode 100', 'tree': 'current-tree', 'parents': ['source']}, calls[2][2])
        self.assertEqual(('/git/refs', 'POST', {'ref': 'refs/tags/android-version-counter', 'sha': 'next'}), calls[3])
        self.assertEqual('ANDROID_VERSION_CODE=100\n', self.output)

    def test_existing_counter_advances_fast_forward_without_force(self):
        calls = self.allocate('Couchjet Android versionCode 600')
        self.assertEqual(['source', 'previous'], calls[3][2]['parents'])
        self.assertEqual('current-tree', calls[3][2]['tree'])
        self.assertEqual({'sha': 'next', 'force': False}, calls[4][2])
        self.assertEqual('ANDROID_VERSION_CODE=601\n', self.output)

    def test_unexpected_tag_refuses_overwrite(self):
        with self.assertRaisesRegex(RuntimeError, 'Unexpected counter'): self.allocate('Release v1')
        self.assertEqual('', self.output)

    def test_failed_counter_update_never_exports_installable_version(self):
        with self.assertRaisesRegex(RuntimeError, 'counter update refused'): self.allocate('Couchjet Android versionCode 600', fail_update=True)
        self.assertEqual('', self.output)

if __name__ == '__main__': unittest.main()
