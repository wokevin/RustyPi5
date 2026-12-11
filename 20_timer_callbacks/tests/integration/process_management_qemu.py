"""Exercise the QEMU demo's single-process listing and termination syscalls."""

import argparse
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import threading
import time


def run(qemu, firmware, image, stop_command):
    """Boot a disposable image and verify process status and termination."""
    with tempfile.TemporaryDirectory(prefix="rustypi5-process-") as temporary:
        variables = Path(temporary) / "vars.fd"
        shutil.copyfile(firmware / "edk2-i386-vars.fd", variables)
        with socket.socket() as reservation:
            reservation.bind(("127.0.0.1", 0))
            port = reservation.getsockname()[1]

        def escape(path):
            return str(path).replace(",", ",,")

        args = [str(qemu), "-machine", "pc", "-accel", "tcg", "-cpu", "max",
                "-smp", "2,sockets=1,cores=2,threads=1", "-m", "512", "-display", "none",
                "-net", "none", "-serial", "stdio",
                "-drive", f"if=pflash,format=raw,unit=0,readonly=on,file={escape(firmware / 'edk2-x86_64-code.fd')}",
                "-drive", f"if=pflash,format=raw,unit=1,file={escape(variables)}",
                "-drive", f"if=ide,index=0,format=raw,snapshot=on,file={escape(image)}",
                "-qmp", f"tcp:127.0.0.1:{port},server=on,wait=off", "-no-reboot", "-no-shutdown"]
        process = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        output, errors = bytearray(), bytearray()

        def drain(stream, target):
            while True:
                byte = stream.read(1)
                if not byte:
                    return
                target.extend(byte)

        threads = [threading.Thread(target=drain, args=(stream, target), daemon=True)
                   for stream, target in ((process.stdout, output), (process.stderr, errors))]
        for thread in threads:
            thread.start()
        connection = monitor = None
        try:
            deadline = time.monotonic() + 15
            while time.monotonic() < deadline:
                try:
                    connection = socket.create_connection(("127.0.0.1", port), timeout=1)
                    break
                except OSError:
                    if process.poll() is not None:
                        raise RuntimeError(errors.decode(errors="replace"))
            if connection is None:
                raise RuntimeError("QEMU monitor did not start")
            connection.settimeout(10)
            monitor = connection.makefile("rwb", buffering=0)
            json.loads(monitor.readline())

            def command(name, arguments=None):
                request = {"execute": name}
                if arguments is not None:
                    request["arguments"] = arguments
                monitor.write(json.dumps(request).encode() + b"\n")
                while True:
                    response = json.loads(monitor.readline())
                    if "error" in response:
                        raise RuntimeError(response)
                    if "return" in response:
                        return response["return"]

            command("qmp_capabilities")

            def wait_for(needle, start=0, seconds=45):
                deadline = time.monotonic() + seconds
                while time.monotonic() < deadline:
                    if needle in output[start:]:
                        return bytes(output[start:]).decode(errors="replace")
                    if process.poll() is not None:
                        break
                    time.sleep(.025)
                raise AssertionError(f"Missing {needle!r}:\n{output.decode(errors='replace')}\n{errors.decode(errors='replace')}")

            prompt = b"User A [ring 3]$ "
            wait_for(prompt)

            def send_line(text, expected):
                start = len(output)
                for byte in text.encode("ascii"):
                    echo_start = len(output)
                    process.stdin.write(bytes([byte]))
                    process.stdin.flush()
                    wait_for(bytes([byte]), echo_start, 5)
                command("human-monitor-command", {"command-line": "sendkey ret 10"})
                return wait_for(expected, start)

            listing = send_line("ps", prompt)
            assert "Tracked process tree (parent not tracked):\r\n" in listing, listing
            assert "PID PPID UID  STATE   CPU PROCESS\r\n" in listing, listing
            assert "1   -    1000 RUNNING 1 user-shell\r\n" in listing, listing
            assert "No such process." in send_line("kill 2", prompt)
            assert "Usage: kill <pid>" in send_line("kill", prompt)

            stopped_start = len(output)
            for byte in stop_command.encode("ascii"):
                echo_start = len(output)
                process.stdin.write(bytes([byte]))
                process.stdin.flush()
                wait_for(bytes([byte]), echo_start, 5)
            command("human-monitor-command", {"command-line": "sendkey ret 10"})
            stopped_output = wait_for(b"Process 1 stopped.\r\n", stopped_start)
            if stop_command == "exit":
                assert "Shell stopped." in stopped_output, stopped_output

            registers = command("human-monitor-command", {"command-line": "info registers -a"})
            shell_cpu = registers.split("CPU#1", 1)[1]
            assert "HLT=1" in shell_cpu and "CPL=0" in shell_cpu, shell_cpu
            print(f"PASS {stop_command}: process listing, invalid PID handling, and ring-0 termination")
        finally:
            if process.poll() is None:
                try:
                    if monitor is not None:
                        command("quit")
                finally:
                    try:
                        process.wait(timeout=10)
                    except subprocess.TimeoutExpired:
                        subprocess.run(["powershell.exe", "-NoProfile", "-Command",
                                        f"Stop-Process -Id {process.pid} -ErrorAction Stop"], check=True)
                        process.wait(timeout=10)
            if monitor is not None:
                monitor.close()
            if connection is not None:
                connection.close()
            for thread in threads:
                thread.join(timeout=2)


def main():
    """Run kill and exit cases against a prepared, disposable QEMU disk."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", type=Path,
                        default=Path(os.environ.get("ProgramFiles", "C:\\Program Files")) / "qemu" / "qemu-system-x86_64.exe")
    parser.add_argument("--image", type=Path,
                        default=Path(__file__).resolve().parents[2] / "target" / "qemu-test-process-management" / "rustypi5-test.img")
    args = parser.parse_args()
    if not args.qemu.is_file():
        parser.error(f"QEMU not found: {args.qemu}")
    if not args.image.is_file():
        parser.error(f"Prepare the disposable disk first with run-qemu.ps1 -Smp 2 -TestName process-management -PrepareOnly -Terminal -NoModel: {args.image}")
    firmware = args.qemu.resolve().parent / "share"
    run(args.qemu.resolve(), firmware, args.image.resolve(), "kill 1")
    run(args.qemu.resolve(), firmware, args.image.resolve(), "exit")


if __name__ == "__main__":
    main()
