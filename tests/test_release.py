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

    def notes_fixture(self, root):
        (root / "tools").mkdir()
        for filename in ("release-notes.sh", "release_notes.py"):
            shutil.copy("tools/" + filename, root / "tools")
        git = root / "git"
        git.write_text("""#!/bin/sh
case "$1" in
    rev-parse) echo false ;;
    tag) printf '%s\\n' v1.2.3 v1.2.2 v1.2.1 ;;
    log)
        [ "$6" = v1.2.2..v1.2.3 ] || exit 12
        printf '%b' "$HISTORY"
        exit "${STATUS:-0}" ;;
    *) exit 11 ;;
esac
""")
        git.chmod(0o700)
        return dict(os.environ, PATH=str(root) + ":" + os.environ["PATH"],
                    GH_REPO="test/project", TAG="v1.2.3", HISTORY="Fix queue refresh")

    def test_release_notes_include_direct_pushes_and_upgrade_advice(self):
        checkout = workflow("release")["jobs"]["publish"]["steps"][0]
        self.assertEqual(checkout["with"]["fetch-depth"], "0")
        with tempfile.TemporaryDirectory() as directory:
            root = pathlib.Path(directory)
            env = self.notes_fixture(root)
            # Simulate NUL-separated git log records with multiple release notes.
            env["HISTORY"] = (r"fix: keep the queue visible (#42)\0Bump FileClaw to 1.2.3\0"
                              r"Refactor credentials\nRe-enter your proxy password after upgrading.\nSaved sites are unchanged.\0"
                              r"Fix sorting in large folders\0ci: update workflow")
            command = ["tools/release-notes.sh", env["TAG"]]
            notes = subprocess.check_output(command, cwd=root, env=env, text=True)
            self.assertTrue(notes.startswith("## Changes\n\n- "))
            self.assertEqual(notes.count("##"), 1)
            self.assertTrue(all(line.startswith("- ") for line in notes.split("\n\n")[1].splitlines()))
            self.assertIn("Keep the queue visible ([#42](https://github.com/test/project/pull/42))", notes)
            self.assertIn("Re-enter your proxy password", notes)
            self.assertIn("Saved sites are unchanged.", notes)
            self.assertIn("Fix sorting in large folders", notes)
            self.assertIn("compare/v1.2.2...v1.2.3", notes)
            for hidden in ("Bump FileClaw", "Refactor credentials", "workflow"):
                self.assertNotIn(hidden, notes)
            env["HISTORY"] = "Bump FileClaw to 1.2.3"
            self.assertIn("- Routine maintenance.", subprocess.check_output(command, cwd=root, env=env, text=True))
            env["STATUS"] = "23"
            result = subprocess.run(command, cwd=root, env=env, capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(result.stdout)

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
            env = self.notes_fixture(root)
            notes = root / "tools/release-notes/v1.2.3.md"
            notes.parent.mkdir()
            notes.write_text("- **View/Edit** now closes quietly.")
            dist = root / "dist"
            dist.mkdir()
            # Simulate both invocations without contacting a release service.
            gh = root / "gh"
            gh.write_text('#!/bin/sh\nif [ "$1" = release ]; then echo "$@" >published; fi\n')
            gh.chmod(0o700)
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
            self.assertIn("--latest", arguments)
            self.assertNotIn("--prerelease", arguments)
            self.assertIn("--notes-file", arguments)
            self.assertTrue((root / "notes.md").read_text().startswith(
                "## Changes\n\n- **View/Edit** now closes quietly.\n\n[Full changelog]"))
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
        for test in ("sftp-check", "resume_e2e", "proxy-check.sh", "tst_sftp_fixture", "tst_main_window",
                     "signs_via_isolated_ssh_agent", "transfer_options_e2e", "search_e2e", "--with-shell"):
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
            image.write_text('#!/bin/sh\nmkdir -p squashfs-root/usr/lib\nln -s "$0.run" squashfs-root/AppRun\n'
                             'ln -s "$0.service" squashfs-root/usr/lib/libKF6Service.so.6\nln -s "$0.png" sample.png\n')
            image.chmod(0o700)
            app = pathlib.Path(str(image) + ".run")
            pathlib.Path(str(image) + ".png").symlink_to(pathlib.Path("screenshots/main-window.png").resolve())
            library = pathlib.Path(str(image) + ".service")
            for command, cache, valid in [
                ("exit 0", "fileclaw", False),
                ('echo invalid > "$FILECLAW_SNAPSHOT"', "fileclaw", False),
                ('cp sample.png "$FILECLAW_SNAPSHOT"', "fileclaw", True),
                # The desktop's own program cache, which the AppImage must not share.
                ('cp sample.png "$FILECLAW_SNAPSHOT"', "ksycoca6", False),
            ]:
                with self.subTest(command=command, cache=cache):
                    library.write_bytes(b"\0" + cache.encode() + b"\0")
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
