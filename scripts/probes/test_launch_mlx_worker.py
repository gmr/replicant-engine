import contextlib
import io
import pathlib
import tempfile
import unittest
from unittest import mock
import launch_mlx_worker


class LaunchTests(unittest.TestCase):
    def test_requires_explicit_paths(self):
        with mock.patch('sys.argv', ['worker']):
            self.assertEqual(launch_mlx_worker.main(), 2)

    def fixture(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        root = pathlib.Path(directory.name)
        binary = root / 'binary'
        binary.write_text('placeholder')
        return root, binary

    def test_incomplete_or_unverified_checkpoint_never_executes(self):
        root, binary = self.fixture()
        for complete, verified in [(False, False), (True, False)]:
            with mock.patch('sys.argv', ['worker', str(root), str(binary)]), \
                 mock.patch.object(launch_mlx_worker.mlx_probe, 'inspect_checkpoint',
                                   return_value={'complete': complete, 'weight_bytes_verified': verified}) as inspect, \
                 mock.patch.object(launch_mlx_worker.os, 'execv') as execute:
                self.assertEqual(launch_mlx_worker.main(), 2)
                inspect.assert_called_once_with(root.resolve(), verify_weights=True)
                execute.assert_not_called()

    def test_verified_checkpoint_executes_exact_binary_and_identity(self):
        root, binary = self.fixture()
        with mock.patch('sys.argv', ['worker', str(root), str(binary)]), \
             mock.patch.object(launch_mlx_worker.mlx_probe, 'inspect_checkpoint',
                               return_value={'complete': True, 'weight_bytes_verified': True,
                                             'model': 'exact-model', 'revision': 'exact-revision'}), \
             mock.patch.object(launch_mlx_worker.os, 'execv') as execute:
            launch_mlx_worker.main()
            execute.assert_called_once_with(str(binary.resolve()),
                                            [str(binary.resolve()), str(root.resolve()),
                                             'exact-model', 'exact-revision'])

    def test_failure_has_no_private_diagnostics(self):
        root, binary = self.fixture()
        output = io.StringIO()
        with mock.patch('sys.argv', ['worker', str(root), str(binary)]), \
             mock.patch.object(launch_mlx_worker.mlx_probe, 'inspect_checkpoint',
                               side_effect=OSError('PRIVATE_PATH_CANARY')), \
             contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
            self.assertEqual(launch_mlx_worker.main(), 2)
        self.assertEqual(output.getvalue(), '')
