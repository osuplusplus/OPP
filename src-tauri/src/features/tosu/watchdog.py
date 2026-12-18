"""Embedded via include_str! and run with system Python -I -S -c after authorization."""
import os
import select
import stat
import subprocess
import sys


def trusted_open(parent, name, directory):
    flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
    fd = os.open(name, flags | (os.O_DIRECTORY if directory else 0), dir_fd=parent)
    info = os.fstat(fd)
    valid_type = stat.S_ISDIR(info.st_mode) if directory else stat.S_ISREG(info.st_mode)
    if not valid_type or info.st_uid != 0 or info.st_mode & 0o022:
        os.close(fd)
        raise PermissionError("unsafe tosu path")
    return fd


def open_program(path):
    # Pin each component after authorization. Never reopen a checked pathname.
    parent = trusted_open(None, "/", True)
    try:
        for name in path.split("/")[1:-1]:
            child = trusted_open(parent, name, True)
            os.close(parent)
            parent = child
        return trusted_open(parent, "tosu", False)
    finally:
        os.close(parent)


def supervise(fd, path):
    # The unprivileged parent holds the only pipe writer. Data or EOF means stop.
    if select.select([0], [], [], 0)[0]:
        return
    process = subprocess.Popen(
        [path], executable="/proc/self/fd/%d" % fd, pass_fds=(fd,),
        cwd="/", env={"PATH": "/usr/bin:/bin", "HOME": "/root", "USER": "root",
                      "OPEN_DASHBOARD_ON_STARTUP": "false"},
        stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )
    try:
        while process.poll() is None:
            if select.select([0], [], [], 0.5)[0]:
                return
        sys.exit(process.returncode)
    finally:
        # Popen owns the unreaped child. Never signal a PID from /proc or argv.
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=2)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


if __name__ == "__main__":
    program = sys.argv[1]
    if program not in ("/usr/bin/tosu", "/usr/local/bin/tosu", "/opt/tosu/tosu"):
        sys.exit(1)
    executable = open_program(program)
    try:
        supervise(executable, program)
    finally:
        os.close(executable)
