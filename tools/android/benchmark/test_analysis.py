import json
from pathlib import Path
import tempfile
import unittest
from analyze import analyze, lifecycle, percentile, codec_balance, report_context


class AnalysisTests(unittest.TestCase):
    def test_text_counter_lifetime_and_decoder_errors(self):
        with tempfile.TemporaryDirectory() as name:
            root=Path(name)
            (root/'report.txt').write_text('video dec=20 shown=35 errors=1 generated=15\nrequested_profile=6 effective_profile=6 source_size=1920x1080\n')
            (root/'logcat.txt').write_text('I Couchjet: video dec=30 shown=53 errors=3 generated=23\nE Couchjet: OpenGL error 0x502 while setting up\n')
            result=report_context(root)
            self.assertEqual(result['session_max_decoder_errors'],3)
            self.assertEqual(result['last_video_diagnostic']['dec'],30)
            self.assertEqual(len(result['error_lines']),1)
            self.assertIn('effective_profile=6',result['native_configuration_lines'][0])
    def test_warmup_and_partial_intervals_excluded_display_deduplicated(self):
        with tempfile.TemporaryDirectory() as name:
            root=Path(name)
            data={'meta.json':dict(measurement_start_ns=1000000000,measurement_end_ns=3000000000,phase='done',configuration_restored=True),
                  'native.json':dict(events=[],presentations=[[0,1,1,False,0,1100000000,True],[0,2,2,True,0,1100000000,True],[0,3,3,False,0,1133333333,True],[0,4,4,False,0,-1,True]]),
                  'telemetry.json':[], 'stats.json':[
                      dict(at_ns=1500000000,interval_start_ns=500000000,fps_presented=1),
                      dict(at_ns=2000000000,interval_start_ns=1500000000,fps_presented=40),
                      dict(at_ns=3000000000,interval_start_ns=2000000000,fps_presented=60),
                      dict(at_ns=3500000000,interval_start_ns=3000000000,fps_presented=1)]}
            for file,value in data.items():(root/file).write_text(json.dumps(value))
            result=analyze(root)
            self.assertEqual(result['window']['stats_samples'],2)
            self.assertAlmostEqual(result['metrics']['fps_presented']['weighted_mean'],160/3)
            self.assertEqual(result['metrics']['fps_presented']['p1'],40)
            self.assertEqual(result['compositor']['unique_presentations'],2)
            self.assertEqual(result['compositor']['duplicate_display_timestamps'],1)
            self.assertAlmostEqual(result['compositor']['gap_ms']['p99'],33.333333)

    def test_boundary_pending_and_plan_cohort_followed_after_window(self):
        events=[[0,1,10,'planned',1],[0,11,0,'terminal',1],[0,11,10,'egl_generated',1],
                [0,12,20,'planned',1],[0,21,0,'terminal',1],[0,21,20,'stream_stop',1]]
        result=lifecycle(events,10,20)
        self.assertEqual((result['pending_start'],result['pending_end']),(1,1))
        self.assertTrue(result['window_balance_ok'])
        self.assertEqual(result['planned_cohort_outcomes'],{'stream_stop':1})
        self.assertEqual(result['planned_cohort_pending'],0)

    def test_codec_carry_is_not_invented_loss(self):
        events=[[1,1,1,'decoded',1],[1,2,1,'render_start',1],[1,3,1,'rendered_ok',1]]
        balance=codec_balance(events)
        self.assertTrue(balance['nonnegative_balance'])
        self.assertEqual(balance['route_pending'],0)
        self.assertEqual(balance['reader_retained'],0)
        self.assertEqual(percentile([],99),None)
        self.assertEqual(percentile([1,2,3],1),1)


if __name__=='__main__':unittest.main()
