"""Linux regression checks run without pkexec, root privileges or an installed tosu."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

script = sys.argv[1]
python = [sys.executable, "-I", "-S", "-c"]
namespace = {"__name__": "test"}
exec(script, namespace)
with tempfile.TemporaryDirectory() as directory:
    fixture = Path(directory, "tosu")
    fixture.write_text("#!/bin/sh\nexec /usr/bin/sleep 30\n")
    fixture.chmod(0o775)
    assert subprocess.run(python + [script, str(fixture)]).returncode != 0
    for path in (fixture, Path("/tmp"), Path("/proc/self")):
        try:
            namespace["trusted_open"](None, str(path), path != fixture)
        except OSError:
            pass
        else:
            raise AssertionError("unexpectedly trusted " + str(path))

    # Exercise the descriptor/pipe lifecycle with a harmless stand-in, bypassing
    # only the production path allowlist and ownership gate in this test.
    runner = script.split('if __name__ == "__main__":')[0] + """
supervise(os.open(sys.argv[1], os.O_RDONLY), sys.argv[1])
"""
    with subprocess.Popen(python + [runner, str(fixture)], stdin=subprocess.PIPE) as watcher:
        children = Path("/proc/%d/task/%d/children" % (watcher.pid, watcher.pid))
        try:
            for _ in range(100):
                child = children.read_text().strip()
                if child:
                    break
                time.sleep(0.02)
            assert child and child.isdigit()
            watcher.stdin.close()
            assert watcher.wait(timeout=5) == 0
            assert not Path("/proc", child).exists()
        finally:
            watcher.stdin.close()
