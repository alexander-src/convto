import importlib.util
import pathlib
import sys
import unittest
from unittest import mock

REPO_ROOT = pathlib.Path(__file__).resolve().parent.parent
GUI_PATH = REPO_ROOT / "src" / "gui.py"


def load_gui_module(module_name="convto_gui"):
    spec = importlib.util.spec_from_file_location(module_name, GUI_PATH)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


gui = load_gui_module()


class TestHeadlessImport(unittest.TestCase):
    def test_imports_cleanly_without_gi(self):
        with mock.patch.dict(sys.modules, {"gi": None, "gi.repository": None}):
            mod = load_gui_module("convto_gui_no_gtk")
        self.assertFalse(mod.HAS_GTK)
        self.assertFalse(mod.HAS_ADW)
        self.assertFalse(hasattr(mod, "ShrinkWindow"))
        self.assertEqual(mod.fmt_bytes(1_500), "1.5 KB")
        self.assertEqual(mod.detect_family([]), "other")


class TestFmtBytes(unittest.TestCase):
    def test_scales(self):
        self.assertEqual(gui.fmt_bytes(0), "0 B")
        self.assertEqual(gui.fmt_bytes(999), "999 B")
        self.assertEqual(gui.fmt_bytes(1_000), "1.0 KB")
        self.assertEqual(gui.fmt_bytes(525_000), "525.0 KB")
        self.assertEqual(gui.fmt_bytes(1_000_000), "1.00 MB")
        self.assertEqual(gui.fmt_bytes(2_500_000), "2.50 MB")
        self.assertEqual(gui.fmt_bytes(1_000_000_000), "1.00 GB")
        self.assertEqual(gui.fmt_bytes(1_250_000_000), "1.25 GB")


class TestDetectFamily(unittest.TestCase):
    def test_empty_paths_returns_other(self):
        self.assertEqual(gui.detect_family([]), "other")

    def test_gif_is_its_own_family(self):
        self.assertEqual(gui.detect_family(["anim.gif"]), "gif")
        self.assertEqual(gui.detect_family(["a.GIF", "b.gif"]), "gif")
        self.assertEqual(gui.detect_family(["anim.gif", "clip.mp4"]), "mixed")
        self.assertEqual(gui.detect_family(["anim.gif", "photo.png"]), "mixed")

    def test_new_image_extensions(self):
        for ext in ("ico", "ppm", "pgm", "pbm", "jpe"):
            with self.subTest(ext=ext):
                self.assertEqual(gui.detect_family([f"sample.{ext}"]), "image")
        self.assertEqual(
            gui.detect_family(["a.ico", "b.ppm", "c.pgm", "d.pbm", "e.jpe", "f.PNG"]),
            "image",
        )

    def test_new_audio_extensions(self):
        for ext in ("wave", "oga", "aif"):
            with self.subTest(ext=ext):
                self.assertEqual(gui.detect_family([f"track.{ext}"]), "audio")
        self.assertEqual(
            gui.detect_family(["a.wave", "b.oga", "c.aif", "d.mp3"]),
            "audio",
        )

    def test_video_pdf_other_and_mixed(self):
        self.assertEqual(gui.detect_family(["movie.mp4", "clip.mkv"]), "video")
        self.assertEqual(gui.detect_family(["report.pdf"]), "pdf")
        self.assertEqual(gui.detect_family(["readme.txt"]), "other")
        self.assertEqual(gui.detect_family(["noext"]), "other")
        self.assertEqual(gui.detect_family(["song.mp3", "report.pdf"]), "mixed")


class TestFormatChoices(unittest.TestCase):
    def test_gif_choices_include_video_and_modern_image_targets(self):
        choices = gui.format_choices("gif")
        targets = [target for _, target, _ in choices]
        self.assertEqual(targets[0], None)
        for expected in ("mp4", "webm", "webp", "avif", "mkv"):
            self.assertIn(expected, targets)
        hevc_entries = [item for item in choices if item[1] == "mp4" and item[2]]
        self.assertEqual(len(hevc_entries), 1)

    def test_other_families_start_with_keep_original(self):
        for fam in ("image", "video", "audio", "pdf", "other", "mixed"):
            with self.subTest(family=fam):
                choices = gui.format_choices(fam)
                self.assertGreaterEqual(len(choices), 1)
                self.assertEqual(choices[0][1], None)
                self.assertFalse(choices[0][2])


class TestBuildShrinkCommand(unittest.TestCase):
    def test_size_mode_with_format_resolution_and_leading_dash_file(self):
        cmd = gui.build_shrink_command(
            "/usr/bin/convto",
            ["-photo.jpg", "normal.jpg"],
            mode="size",
            notify=True,
            target_size="  500 KB ",
            target_format="webp",
            max_dim=1920,
            family="image",
        )
        self.assertEqual(
            cmd,
            [
                "/usr/bin/convto",
                "shrink",
                "--json",
                "--notify",
                "--target-size",
                "500 KB",
                "--to",
                "webp",
                "--max-dim",
                "1920",
                "--",
                "-photo.jpg",
                "normal.jpg",
            ],
        )

    def test_percent_and_quality_and_lossless_modes(self):
        pct_cmd = gui.build_shrink_command(
            "convto",
            ["a.png"],
            mode="percent",
            percent=60,
            family="image",
        )
        self.assertEqual(
            pct_cmd,
            ["convto", "shrink", "--json", "--percent", "60", "--", "a.png"],
        )

        qual_cmd = gui.build_shrink_command(
            "convto",
            ["a.png"],
            mode="quality",
            quality=78,
            lossless=False,
            strip_metadata=False,
            in_place=True,
            family="image",
        )
        self.assertEqual(
            qual_cmd,
            [
                "convto",
                "shrink",
                "--json",
                "--quality",
                "78",
                "--keep-metadata",
                "--in-place",
                "--",
                "a.png",
            ],
        )

        lossless_cmd = gui.build_shrink_command(
            "convto",
            ["a.png"],
            mode="quality",
            quality=78,
            lossless=True,
            family="image",
        )
        self.assertEqual(
            lossless_cmd,
            ["convto", "shrink", "--json", "--lossless", "--", "a.png"],
        )

    def test_video_and_gif_flags(self):
        vid_cmd = gui.build_shrink_command(
            "convto",
            ["clip.mp4"],
            mode="size",
            target_size="10 MB",
            target_format="mp4",
            hevc=True,
            family="video",
            preset="slow",
            two_pass=False,
        )
        self.assertEqual(
            vid_cmd,
            [
                "convto",
                "shrink",
                "--json",
                "--target-size",
                "10 MB",
                "--to",
                "mp4",
                "--hevc",
                "--preset",
                "slow",
                "--no-two-pass",
                "--",
                "clip.mp4",
            ],
        )

        gif_to_mp4 = gui.build_shrink_command(
            "convto",
            ["anim.gif"],
            mode="size",
            target_size="2 MB",
            target_format="mp4",
            family="gif",
            preset="fast",
            two_pass=False,
        )
        self.assertIn("--preset", gif_to_mp4)
        self.assertIn("--no-two-pass", gif_to_mp4)

        gif_to_webp = gui.build_shrink_command(
            "convto",
            ["anim.gif"],
            mode="size",
            target_size="2 MB",
            target_format="webp",
            family="gif",
            preset="fast",
            two_pass=False,
        )
        self.assertNotIn("--preset", gif_to_webp)
        self.assertNotIn("--no-two-pass", gif_to_webp)

    def test_unknown_mode_raises(self):
        with self.assertRaises(ValueError):
            gui.build_shrink_command("convto", ["a.png"], mode="bogus")


class TestSummarizeEvents(unittest.TestCase):
    def test_shrunk_and_optimal_success(self):
        res = gui.summarize_events(
            [
                {
                    "status": "shrunk",
                    "output": "/tmp/dir/photo-shrunk.jpg",
                    "original_bytes": 1_000_000,
                    "final_bytes": 400_000,
                    "saved_percent": 60.0,
                    "detail": "q=78",
                }
            ],
            "",
            0,
        )
        self.assertFalse(res["is_error"])
        self.assertFalse(res["can_retry"])
        self.assertEqual(res["ok_count"], 1)
        self.assertEqual(res["headline"], "Done (1 shrunk)")
        self.assertEqual(res["text"], "photo-shrunk.jpg: 1.00 MB -> 400.0 KB (-60.0%, q=78)")

        opt = gui.summarize_events(
            [
                {
                    "status": "optimal",
                    "source": "/tmp/dir/tiny.png",
                    "reason": "already under target",
                }
            ],
            "",
            0,
        )
        self.assertFalse(opt["is_error"])
        self.assertFalse(opt["can_retry"])
        self.assertEqual(opt["headline"], "Done (already optimal)")
        self.assertEqual(opt["text"], "tiny.png: already under target")

    def test_error_includes_source_basename_and_allows_retry(self):
        res = gui.summarize_events(
            [
                {
                    "status": "error",
                    "source": "/home/user/pics/corrupt.png",
                    "error": "magick failed",
                }
            ],
            "",
            1,
        )
        self.assertTrue(res["is_error"])
        self.assertTrue(res["can_retry"])
        self.assertEqual(res["ok_count"], 0)
        self.assertEqual(res["err_count"], 1)
        self.assertEqual(res["headline"], "Finished with errors")
        self.assertEqual(res["text"], "corrupt.png: Error: magick failed")

    def test_error_without_source_falls_back_cleanly(self):
        res = gui.summarize_events(
            [{"status": "error", "error": "missing backend"}],
            "",
            1,
        )
        self.assertEqual(res["text"], "Error: missing backend")
        self.assertTrue(res["can_retry"])

    def test_partial_success_does_not_enable_retry(self):
        res = gui.summarize_events(
            [
                {
                    "status": "shrunk",
                    "output": "/tmp/good-shrunk.jpg",
                    "original_bytes": 500_000,
                    "final_bytes": 250_000,
                    "saved_percent": 50.0,
                    "detail": "q=80",
                },
                {
                    "status": "error",
                    "source": "/tmp/bad.jpg",
                    "error": "corrupt header",
                },
            ],
            "",
            1,
        )
        self.assertTrue(res["is_error"])
        self.assertFalse(res["can_retry"])
        self.assertEqual(res["ok_count"], 1)
        self.assertEqual(res["err_count"], 1)

    def test_overflow_summary_more_than_six_lines(self):
        events = [
            {
                "status": "optimal",
                "source": f"/tmp/file_{i}.png",
                "reason": "already optimal",
            }
            for i in range(9)
        ]
        res = gui.summarize_events(events, "", 0)
        self.assertEqual(len(res["lines"]), 9)
        rendered = res["text"].splitlines()
        self.assertEqual(len(rendered), 7)
        self.assertEqual(rendered[-1], "... and 3 more")

        exact_six = gui.summarize_events(events[:6], "", 0)
        self.assertEqual(len(exact_six["text"].splitlines()), 6)
        self.assertNotIn("... and", exact_six["text"])

    def test_empty_events_stderr_and_returncode_fallback(self):
        with_stderr = gui.summarize_events([], "error: invalid target size\n", 2)
        self.assertTrue(with_stderr["is_error"])
        self.assertTrue(with_stderr["can_retry"])
        self.assertEqual(with_stderr["err_count"], 1)
        self.assertEqual(with_stderr["text"], "error: invalid target size")

        no_stderr = gui.summarize_events([], "", 127)
        self.assertTrue(no_stderr["is_error"])
        self.assertTrue(no_stderr["can_retry"])
        self.assertIn("127", no_stderr["text"])

    def test_cancellation(self):
        empty_cancel = gui.summarize_events([], "terminated", -15, cancelled=True)
        self.assertTrue(empty_cancel["cancelled"])
        self.assertTrue(empty_cancel["is_error"])
        self.assertTrue(empty_cancel["can_retry"])
        self.assertEqual(empty_cancel["headline"], "Cancelled")
        self.assertEqual(empty_cancel["text"], "Cancelled by user.")

        partial_cancel = gui.summarize_events(
            [
                {
                    "status": "shrunk",
                    "output": "/tmp/a-shrunk.jpg",
                    "original_bytes": 100_000,
                    "final_bytes": 50_000,
                    "saved_percent": 50.0,
                    "detail": "q=75",
                }
            ],
            "terminated",
            -15,
            cancelled=True,
        )
        self.assertEqual(partial_cancel["headline"], "Stopped (1 shrunk)")
        self.assertTrue(partial_cancel["can_retry"])
        self.assertIn("a-shrunk.jpg", partial_cancel["text"])


class TestRunShrinkProcess(unittest.TestCase):
    def test_large_stderr_does_not_deadlock_stdout_reader(self):
        script = (
            "import json, sys\n"
            "sys.stderr.write('x' * 262144)\n"
            "sys.stderr.flush()\n"
            "print(json.dumps({'status': 'optimal', 'source': 'a.png', 'reason': 'ok'}), flush=True)\n"
        )
        seen = []
        code, events, stderr, cancelled = gui.run_shrink_process(
            [sys.executable, "-c", script],
            on_event=lambda ev, count: seen.append((ev["status"], count)),
        )
        self.assertEqual(code, 0)
        self.assertFalse(cancelled)
        self.assertEqual(len(events), 1)
        self.assertEqual(seen, [("optimal", 1)])
        self.assertEqual(len(stderr), 262144)

    def test_spawn_failure_returns_error_cleanly(self):
        tracked = []
        code, events, stderr, cancelled = gui.run_shrink_process(
            ["/nonexistent-convto-binary-path-xyz"],
            on_proc=tracked.append,
        )
        self.assertNotEqual(code, 0)
        self.assertEqual(events, [])
        self.assertFalse(cancelled)
        self.assertTrue(len(stderr) > 0)
        self.assertEqual(tracked[-1], None)

    def test_cancellation_terminates_running_process(self):
        script = (
            "import json, sys, time\n"
            "print(json.dumps({'status': 'optimal', 'source': 'a.png', 'reason': 'ok'}), flush=True)\n"
            "time.sleep(30)\n"
        )
        state = {"proc": None, "cancelled": False}

        def on_proc(proc):
            state["proc"] = proc

        def on_event(_ev, _count):
            state["cancelled"] = True
            if state["proc"] is not None:
                state["proc"].terminate()

        code, events, _stderr, cancelled = gui.run_shrink_process(
            [sys.executable, "-c", script],
            on_event=on_event,
            on_proc=on_proc,
            is_cancelled=lambda: state["cancelled"],
        )
        self.assertTrue(cancelled)
        self.assertNotEqual(code, 0)
        self.assertEqual(len(events), 1)
        self.assertIsNone(state["proc"])


if __name__ == "__main__":
    unittest.main()
