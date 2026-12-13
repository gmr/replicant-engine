"""Offline checks for the Swift probe's process boundary."""

import contextlib
import io
import json
import subprocess
import unittest
import unittest.mock

import swift_mlx_probe


class SupervisorTests(unittest.TestCase):
    def invoke(self, complete, outcome):
        output = io.StringIO()
        with (unittest.mock.patch("sys.argv", [
                "probe", "/unused/model", "--binary", "/unused/worker"]),
              unittest.mock.patch.object(
                  swift_mlx_probe.mlx_probe, "inspect_checkpoint",
                  return_value={"complete": complete}) as inspect,
              unittest.mock.patch.object(
                  swift_mlx_probe.subprocess, "run",
                  side_effect=outcome) as run,
              contextlib.redirect_stdout(output)):
            status = swift_mlx_probe.main()
        self.assertTrue(inspect.call_args.kwargs["verify_weights"])
        return status, json.loads(output.getvalue()), run

    def test_mismatched_checkpoint_never_launches(self):
        status, _, run = self.invoke(False, None)
        self.assertNotEqual(status, 0)
        run.assert_not_called()

    def test_deadline_reports_failure(self):
        status, report, run = self.invoke(
            True, subprocess.TimeoutExpired("worker", 300))
        self.assertNotEqual(status, 0)
        self.assertEqual(report["runtime"]["error"],
                         "deadline_exceeded_worker_reaped")
        self.assertEqual(run.call_args.kwargs["timeout"], 300)

    def test_invalid_worker_output_is_not_retained(self):
        status, report, _ = self.invoke(True, [subprocess.CompletedProcess(
            [], 1, stdout=b"untrusted private content", stderr=b"details")])
        self.assertNotEqual(status, 0)
        self.assertEqual(report["runtime"],
                         {"error": "launch_or_report_failed"})


if __name__ == "__main__":
    unittest.main()
