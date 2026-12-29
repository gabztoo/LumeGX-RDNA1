"""Modern title/shown logs, schema rejection, missing evidence and private metadata."""
import contextlib
import io
import json
import tempfile
import unittest
from pathlib import Path
import log_report as report
from test_log_report import LOG

class Current(unittest.TestCase):
    def test_current_title_clock(self):
        s = LOG.replace("times between presents over 100 frames:", "times between title presents over 100 intervals (nearest-rank percentiles, this window only; lows need a pooled capture):")
        self.assertEqual(report.summarise(report.parse_log(s.splitlines()))["title_windows"]["frames_in_present_windows"],100)
    def test_shown_and_title_dropped_separate(self):
        line = ("frame generation: shown pictures (generated and the title's own, not title fps) 45.0 a second; between them shortest 0.5 ms, median 16.7, 95th percentile 49.0, longest 59.0; 40 of 200 under 8 ms (20.0%), 70 over 25 ms (35.0%), 3 pauses of 250 ms or more left out; 10 of the title's own shown late, 8 title pictures let go; 5 generated let go (2 overdue, 3 superseded); 3 pictures that waited shown 3.00 ms after their deadline on average, 4.0 ms at the latest")
        shown = report.summarise(report.parse_log([line]))["shown"]
        self.assertEqual((shown["pictures"], shown["late_total"], shown["title_dropped"], shown["let_go_total"]), (200,10,8,5))
    def test_card_clock_and_reasons(self):
        line = ("frame generation: pictures shown 47.2 a second; between them shortest 8.9 ms, median 21.3, 95th percentile 24.0, longest 43.5 (by the card's clock); 0 of 236 under 8 ms, 9 over 25 ms; 1 of the title's own shown late, 3 generated let go (2 overdue, 1 for the next frame, 0 at a resize); the first made 40.1 ms after the title's present")
        shown = report.summarise(report.parse_log([line]))["shown"]
        self.assertEqual((shown["pictures"], shown["late_total"], shown["let_go_total"]), (236,1,3))
    def test_host_pipeline_is_no_name(self):
        self.assertEqual(report.anonymise("draws without a host pipeline; host=PC-1"), "draws without a host pipeline; <redacted>")
    def test_menu_is_not_gameplay(self):
        r = report.summarise(report.parse_log(LOG.splitlines()), min_draws=10000)
        self.assertEqual(r["title_windows"]["windows"],0)
        self.assertIsNone(r["title_windows"]["window_fps_median"])
    def test_unknown_budget(self):
        r = report.summarise(report.parse_log(LOG.replace("budget of 5335 MB", "budget of 0 MB").splitlines()))
        self.assertIsNone(r["vram"]["peak_pct_of_budget"])
        self.assertIsNone(r["vram"]["over_budget_share"])
        self.assertIn("0/0 known-budget", report.render(r, "input"))
    def test_reject_wrong_frame_columns(self):
        self.assertEqual(report.parse_frames("time,duration\n50,250000\n"), [])
        self.assertEqual(report.parse_frames("frame_time_ms,tag\n33.5,42\n"), [])
    def test_paths_and_addresses_do_not_leak_via_json(self):
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp)/"private-person.log"
            p.write_text(LOG.replace("adapter=AMD", "adapter=owner@example.com AMD"))
            with contextlib.redirect_stdout(io.StringIO()) as output:
                self.assertEqual(report.main(["--json",str(p)]),0)
            data=json.loads(output.getvalue())
            self.assertEqual(data["source"],"input.log")
            self.assertNotIn("owner@example.com",output.getvalue())
    def test_current_object_detail_line(self):
        # crates/larp-hle/src/settings.rs, `lod_scale_once`
        for by in ("lod_scale", "draw_scale"):
            line = f"settings: object detail distance put back to 0.5, as {by} asks (the title had stored 1)"
            r = report.summarise(report.parse_log([line]))
            self.assertEqual(r["context"].get("lod_put_back"), (0.5, 1.0))
            self.assertTrue(any("object detail distance" in w for w in r["warnings"]))
    def test_older_object_detail_line(self):
        line = "settings: object detail distance put back to 0.5 (the title's LOD start-up stored 1)"
        self.assertEqual(report.parse_log([line])["context"].get("lod_put_back"), (0.5, 1.0))
    def test_texture_levels_dropped_by_the_layer(self):
        # crates/larp-gpu/src/cardmem.rs, `Act::Drop`: the only line that says the levels the layer took off
        line = ("card memory: full, 5600 MB in use of a budget of 5335 MB for 12 s: the system moves what is past the budget to the PC's memory and the card's frames take many times longer. Streamed textures are now 1 levels below the title's choice, for this run (LARP_TEXTURE_AUTO=0 leaves them as set); a lower upscaler mode or texture detail in the settings keeps the card under its budget")
        for said in (line, line.replace("now 1 levels", "now one level")):
            log = report.parse_log([said])
            self.assertEqual(len(log["full_events"]), 1)
            self.assertEqual(log["context"].get("stream_levels_below"), 1)
            self.assertTrue(any("quality cut" in w for w in report.summarise(log)["warnings"]))

    def test_current_frame_generation_line(self):
        # crates/larp-gpu/src/dlssfg.rs: the rate is `times()`, a whole number, a fraction or automatic
        for name, rate in (("MVFG", "3x"), ("FSR", "2x"), ("MVFG", "1.2x"), ("MVFG", "auto 30"), ("HelixSR", "2x")):
            line = f"{name} frame generation: on, 2 generated to each frame of the title at the most ({rate}) generated_each=2"
            self.assertEqual(report.parse_log([line])["context"].get("frame_generation"), f"{name} {rate}")


if __name__ == "__main__":
    unittest.main()
