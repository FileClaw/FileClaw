"""Regression checks for the integration and release gates. Run from repo root."""
import os
import pathlib
import shutil
import subprocess
import tempfile
import unittest

import yaml


def workflow(name):
    path = pathlib.Path(".github/workflows", name + ".yml")
    return yaml.load(path.read_text(), Loader=yaml.BaseLoader)


class ReleaseChecks(unittest.TestCase):
    def test_rejects_mismatched_release_tag(self):
        steps = workflow("release")["jobs"]["appimage"]["steps"]
        check = next(step["run"] for step in steps if "TAG" in step.get("env", {}))
        result = subprocess.run(["bash", "-ec", check], env=dict(os.environ, TAG="v999.999.999"),
                                capture_output=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"does not match", result.stdout)

    def test_release_notes_use_actual_cli_output_and_propagate_failure(self):
        with tempfile.TemporaryDirectory() as directory:
            gh = pathlib.Path(directory, "gh")
            gh.write_text("""#!/bin/sh
[ "$1" = api ] || exit 11
[ "$3" = POST ] || exit 12
[ "$4" = repos/test/project/releases/generate-notes ] || exit 13
[ "$6" = tag_name=v1.2.3 ] || exit 14
echo '* Queue refresh by @somebody in https://github.com/test/project/pull/42'
echo '* Update lib by @dependabot[bot] in https://github.com/test/project/pull/43'
echo '## New Contributors'
exit "$STATUS"
""")
            gh.chmod(0o700)
            env = dict(os.environ, PATH=directory + ":" + os.environ["PATH"],
                       GH_REPO="test/project", STATUS="0")
            command = ["bash", "tools/release-notes.sh", "v1.2.3"]
            notes = subprocess.run(command, env=env, capture_output=True,
                                   text=True, check=True).stdout
            self.assertIn("Queue refresh ([#42](https://github.com/test/project/pull/42))", notes)
            self.assertIn("## Dependency updates", notes)
            self.assertNotIn("@somebody", notes)
            self.assertNotIn("New Contributors", notes)
            env["STATUS"] = "23"
            self.assertEqual(subprocess.run(command, env=env, capture_output=True).returncode, 23)

    def test_integration_stops_when_build_fails(self):
        with tempfile.TemporaryDirectory() as directory:
            cargo = pathlib.Path(directory, "cargo")
            cargo.write_text("#!/bin/sh\nexit 41\n")
            cargo.chmod(0o700)
            env = dict(os.environ, PATH=directory + ":" + os.environ["PATH"])
            result = subprocess.run(["bash", "tools/integration.sh"], env=env)
            self.assertEqual(result.returncode, 41)

    def test_publish_requires_artifacts_and_checksums_metadata(self):
        publish = workflow("release")["jobs"]["publish"]["steps"][-1]["run"]
        with tempfile.TemporaryDirectory() as directory:
            root = pathlib.Path(directory)
            (root / "tools").mkdir()
            shutil.copy("tools/release-notes.sh", root / "tools")
            dist = root / "dist"
            dist.mkdir()
            # Simulate both invocations without contacting a release service.
            gh = root / "gh"
            gh.write_text('#!/bin/sh\nif [ "$1" = release ]; then echo "$@" >published; fi\n')
            gh.chmod(0o700)
            env = dict(os.environ, PATH=directory + ":" + os.environ["PATH"],
                       GH_REPO="test/project", TAG="v1.2.3")
            def attempt():
                return subprocess.run(["bash", "-eo", "pipefail", "-c", publish],
                                      cwd=root, env=env, capture_output=True)
            image = dist / "FileClaw-1.2.3-x86_64.AppImage"
            image.write_bytes(b"test")
            self.assertNotEqual(attempt().returncode, 0)
            (dist / "build-info.txt").write_text("example build")
            image.write_bytes(b"")
            self.assertNotEqual(attempt().returncode, 0)
            self.assertFalse((dist / "published").exists())
            image.write_bytes(b"test")
            self.assertEqual(attempt().returncode, 0)
            arguments = (dist / "published").read_text().split()
            for item in (image.name, "build-info.txt"):
                self.assertIn("./" + item if item == image.name else item, arguments)
                self.assertIn(item, (dist / "SHA256SUMS").read_text())
            subprocess.run(["sha256sum", "--check", "SHA256SUMS"], cwd=dist,
                           capture_output=True, check=True)

    def test_package_snapshot_is_used_and_failures_stop_the_build(self):
        with tempfile.TemporaryDirectory() as directory:
            root = pathlib.Path(directory)
            apt = root / "apt-get"
            apt.write_text("""#!/bin/bash
for arg in "$@"; do
    case "$arg" in
        Dir::Etc::sourcelist=*) cat "${arg#*=}" >>"$LOG" ;;
    esac
done
if grep -q snapshot.ubuntu.com "$LOG"; then exit 42; fi
""")
            apt.chmod(0o700)
            log = root / "sources"
            env = dict(os.environ, PATH=directory + ":" + os.environ["PATH"],
                       LOG=str(log), TMPDIR=directory)
            # Copy the script so even a failed test cannot package the checkout.
            script = root / "appimage.sh"
            shutil.copy("tools/appimage.sh", script)
            result = subprocess.run(["bash", script, "deps"], env=env)
            self.assertEqual(result.returncode, 42)
            self.assertRegex(log.read_text(), r"https://snapshot.ubuntu.com/ubuntu/[0-9]{8}T000000Z/ resolute-security")

    def test_integration_uses_disposable_servers(self):
        ci = workflow("ci")
        self.assertIn("workflow_call", ci["on"])
        steps = ci["jobs"]["integration"]["steps"]
        self.assertTrue(any("tools/integration.sh" in step.get("run", "") for step in steps))
        self.assertIn("tools/desktop-tests.sh", steps[-1]["run"])
        script = pathlib.Path("tools/integration.sh").read_text()
        for test in ("sftp-check", "resume_e2e", "proxy-check.sh", "tst_sftp_fixture.qml",
                     "signs_via_isolated_ssh_agent", "transfer_options_e2e"):
            self.assertIn(test, script)

    def test_release_requires_ci_and_smoke_test(self):
        jobs = workflow("release")["jobs"]
        self.assertEqual(jobs["checks"]["uses"], "./.github/workflows/ci.yml")
        self.assertEqual(set(jobs["publish"]["needs"]), {"checks", "appimage"})
        steps = jobs["appimage"]["steps"]
        smoke = next(i for i, step in enumerate(steps) if "smoke-appimage.sh" in step.get("run", ""))
        upload = next(i for i, step in enumerate(steps) if "upload-artifact" in step.get("uses", ""))
        self.assertLess(smoke, upload)

    def test_smoke_checks_window_contents(self):
        with tempfile.TemporaryDirectory() as directory:
            image = pathlib.Path(directory, "test.AppImage")
            image.write_text('#!/bin/sh\nmkdir squashfs-root\nln -s "$0.run" squashfs-root/AppRun\nln -s "$0.png" sample.png\n')
            image.chmod(0o700)
            app = pathlib.Path(str(image) + ".run")
            pathlib.Path(str(image) + ".png").symlink_to(pathlib.Path("screenshots/main-window.png").resolve())
            for command, valid in [
                ("exit 0", False),
                ('echo invalid > "$FILECLAW_SNAPSHOT"', False),
                ('cp sample.png "$FILECLAW_SNAPSHOT"', True),
            ]:
                with self.subTest(command=command):
                    app.write_text("#!/bin/sh\n" + command + "\n")
                    app.chmod(0o700)
                    result = subprocess.run(["bash", "tools/smoke-appimage.sh", image], check=False)
                    self.assertEqual(result.returncode == 0, valid)

    def test_pinned_inputs_and_read_only_source(self):
        image = workflow("release")["jobs"]["appimage"]["container"]
        self.assertRegex(image, r"@sha256:[0-9a-f]{64}$")
        script = pathlib.Path("tools/appimage.sh").read_text()
        self.assertIn("docker.io/library/" + image, script)
        self.assertRegex(script, r"rust_version=\d+\.\d+\.\d+")
        self.assertIn("$repo:/input:ro", script)
        self.assertIn("cp -r /input/", script)
        self.assertIn("dpkg-query -W", script)
        self.assertNotIn("chown -R", script)


if __name__ == "__main__":
    unittest.main()
