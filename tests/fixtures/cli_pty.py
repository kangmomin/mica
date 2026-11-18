"""Pinned O2 comparisons on a real terminal; exit 77 when PTYs are unavailable."""
import os
import pty
import re
import resource
import select
import subprocess
import sys
import tempfile
import time


def normalized(data):
    data = re.sub(rb"Run Time: real \d+\.\d{3} user \d+\.\d{6} sys \d+\.\d{6}",
                  b"Run Time: <measured>", data)
    return re.sub(rb"(?:SQLite version|Mica) [^\r\n]*", b"VERSION", data)


def receive(master, child, until=None):
    result = b""
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        ready, _, _ = select.select([master], [], [], 0.05)
        if ready:
            try:
                chunk = os.read(master, 65536)
            except OSError as error:
                if error.errno == 5:  # Linux PTY EOF
                    return result
                raise
            if not chunk:
                return result
            result += chunk
            if until is not None and result.endswith(until):
                return result
        elif child.poll() is not None:
            return result
    raise AssertionError("PTY timeout waiting for %r; received %r" % (until, result))


def run(exe, root, prompt, redirect=None):
    try:
        master, slave = pty.openpty()
    except OSError as error:
        print("PTY allocation unavailable: %s" % error)
        raise SystemExit(77)
    child = None
    try:
        args = [exe, "-init", "e"]
        args += ["-cmd", '.prompt "P> " "C> "'] if prompt else ["-batch"]
        args += [":memory:"]
        child = subprocess.Popen(args, cwd=root, env={"PATH": "/usr/bin:/bin"},
                                 stdin=slave if prompt else subprocess.PIPE,
                                 stdout=slave, stderr=slave)
        os.close(slave)
        slave = None
        if prompt:
            output = receive(master, child, b"P> ")
            assert output.endswith(b"P> "), output
            for source, marker in [(b"SELECT\n", b"C> "),
                                   (b"7;\n", b"7\r\nP> "),
                                   (b".print flushed\n", b"flushed\r\nP> ")]:
                os.write(master, source)
                part = receive(master, child, marker)
                assert part.endswith(marker), part
                output += part
            os.write(master, b".quit\n")
            output += receive(master, child)
        else:
            child.stdin.write((b"." + redirect + b" /dev/stdout\nSELECT 17; SELECT abs(-9223372036854775808);\n") if redirect else b".timer on\nSELECT abs(-9223372036854775808);\n")
            child.stdin.close()
            output = receive(master, child)
        status = child.wait(timeout=10)
        return status, normalized(output)
    finally:
        if child is not None and child.poll() is None:
            child.kill()
            child.wait()
        if slave is not None:
            os.close(slave)
        os.close(master)


def main():
    mica, oracle = map(os.path.abspath, sys.argv[1:])
    with tempfile.TemporaryDirectory(prefix="mica-cli-pty-") as root:
        with open(os.path.join(root, "e"), "wb"):
            pass
        for prompt in [False, True]:
            expected = run(oracle, root, prompt)
            actual = run(mica, root, prompt)
            assert actual == expected, ("prompt" if prompt else "timer", actual, expected)
        for redirect in [b"output", b"once"]:
            assert run(mica, root, False, redirect) == run(oracle, root, False, redirect), redirect
        for limit in [4, 5]:
            def restricted():
                resource.setrlimit(resource.RLIMIT_NOFILE, (limit, limit))
            source = b".bogus\nSELECT 7;\n" if limit == 4 else b".print x\n.open :memory:\n.output f\n.bogus\n.print y\n.output stdout\nSELECT 7;\n"
            captures = []
            if limit == 5:
                subprocess.run([oracle, os.path.join(root, "descriptor.db"), "CREATE TABLE t(x);"], check=True, capture_output=True)
            for exe in [oracle, mica]:
                result = subprocess.run([exe, "-batch", "descriptor.db" if limit == 5 else ":memory:"], input=source, cwd=root,
                                        env={"PATH": "/usr/bin:/bin"}, capture_output=True, preexec_fn=restricted)
                target = os.path.join(root, "f")
                file = open(target, "rb").read() if os.path.exists(target) else b""
                if os.path.exists(target):
                    os.unlink(target)
                captures.append((result.returncode, result.stdout, result.stderr, file))
            assert captures[0] == captures[1], (limit, captures)
    print("PTY timer/error and prompt/flush comparisons passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
