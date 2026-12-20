"""Optional AsyncSSH SFTP-only fixture for run.py, inside its network namespace."""

import asyncio
import os
import signal
import subprocess
import sys
import tempfile
from pathlib import Path

import asyncssh


class TestServer(asyncssh.SSHServer):
    def auth_completed(self):
        print("AsyncSSH login", file=sys.stderr, flush=True)


async def serve(root):
    done = asyncio.Event()
    loop = asyncio.get_running_loop()
    for sig in (signal.SIGTERM, signal.SIGINT):
        loop.add_signal_handler(sig, done.set)
    async with asyncssh.listen(
        "127.0.0.1",
        40222,
        server_factory=TestServer,
        server_host_keys=[str(root / "host_key")],
        authorized_client_keys=str(root / "client_key.pub"),
        sftp_factory=lambda chan: asyncssh.SFTPServer(
            chan, chroot=str(root / "remote")
        ),
        compression_algs=["none"],
    ):
        print("Fixture directory:", root, flush=True)
        print("Press Ctrl+C to stop the server.", flush=True)
        await done.wait()


if __name__ == "__main__":
    if (
        os.geteuid() == 0
        or os.readlink("/proc/self/ns/net")
        == os.environ.get("_PARENT_NET", os.readlink("/proc/self/ns/net"))
        or len(subprocess.check_output(["ip", "-o", "link"]).splitlines()) != 1
    ):
        sys.exit("Use run.py --asyncssh as an ordinary user")
    print("AsyncSSH", asyncssh.__version__, file=sys.stderr)
    with tempfile.TemporaryDirectory(prefix="fileclaw-asyncssh-") as directory:
        root = Path(directory)
        (root / "remote").mkdir()
        (root / "local").mkdir()
        for key in ["host_key", "client_key"]:
            subprocess.run(
                ["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", root / key],
                check=True,
            )
        asyncio.run(serve(root))
