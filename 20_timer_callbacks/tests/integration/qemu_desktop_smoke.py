"""Exercise the opt-in QEMU desktop on a prepared disposable image.

Run after run-qemu.ps1 -Desktop -NoModel -PrepareOnly -TestName desktop-check.
The test uses snapshot mode, a private firmware copy, and no network device.
"""

import argparse
import json
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import threading
import time


def run(qemu, image, no_ps2=False):
    with tempfile.TemporaryDirectory(prefix="rustypi5-desktop-") as temporary:
        work = Path(temporary)
        firmware = qemu.parent / "share"
        variables = work / "vars.fd"
        screenshot = work / "screen.ppm"
        shutil.copyfile(firmware / "edk2-i386-vars.fd", variables)
        with socket.socket() as reservation:
            reservation.bind(("127.0.0.1", 0))
            port = reservation.getsockname()[1]
        escape = lambda path: str(path).replace(",", ",,")
        machine = "pc,i8042=off" if no_ps2 else "pc"
        args = [str(qemu), "-machine", machine, "-accel", "tcg", "-cpu", "max", "-smp", "4",
                "-m", "512", "-display", "none", "-nic", "none", "-serial", "stdio",
                "-drive", f"if=pflash,format=raw,unit=0,readonly=on,file={escape(firmware / 'edk2-x86_64-code.fd')}",
                "-drive", f"if=pflash,format=raw,unit=1,file={escape(variables)}",
                "-drive", f"if=ide,index=0,format=raw,snapshot=on,file={escape(image)}",
                "-qmp", f"tcp:127.0.0.1:{port},server=on,wait=off", "-no-reboot"]
        process = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        output, errors = bytearray(), bytearray()
        def drain(stream, target):
            while True:
                chunk = stream.read(1)
                if not chunk:
                    return
                target.extend(chunk)
        threads = [threading.Thread(target=drain, args=(stream, target), daemon=True)
                   for stream, target in ((process.stdout, output), (process.stderr, errors))]
        for thread in threads:
            thread.start()
        connection = monitor = None
        try:
            deadline = time.monotonic() + 20
            while time.monotonic() < deadline:
                try:
                    connection = socket.create_connection(("127.0.0.1", port), timeout=1)
                    break
                except OSError:
                    if process.poll() is not None:
                        raise RuntimeError(errors.decode(errors="replace"))
                    time.sleep(.05)
            if connection is None:
                raise RuntimeError("QMP did not start")
            connection.settimeout(15)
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
            def wait_serial(needle, start=0):
                deadline = time.monotonic() + 45
                while time.monotonic() < deadline:
                    if needle in output[start:]:
                        return
                    if process.poll() is not None:
                        break
                    time.sleep(.05)
                raise AssertionError(f"Missing {needle!r}: {output.decode(errors='replace')} {errors.decode(errors='replace')}")
            def frame():
                command("screendump", {"filename": str(screenshot)})
                data = screenshot.read_bytes()
                magic, size, maximum, pixels = data.split(b"\n", 3)
                assert magic == b"P6" and maximum == b"255"
                width, height = map(int, size.split())
                assert len(pixels) == width * height * 3
                return width, height, pixels
            def pixel(frame_data, x, y):
                width, _, pixels = frame_data
                offset = (y * width + x) * 3
                return tuple(pixels[offset:offset + 3])
            def wait_frame(predicate, description):
                deadline = time.monotonic() + 35
                while time.monotonic() < deadline:
                    image_data = frame()
                    if predicate(image_data):
                        return image_data
                    if process.poll() is not None:
                        break
                    time.sleep(.2)
                raise AssertionError(f"Missing {description}; serial: {output.decode(errors='replace')}")
            def key(name):
                command("human-monitor-command", {"command-line": "sendkey " + name + " 20"})
                time.sleep(.2)
            def mouse(events):
                command("input-send-event", {"events": events})
                time.sleep(.2)
            def relative(axis, value):
                mouse([{"type": "rel", "data": {"axis": axis, "value": value}}])
            def click():
                for down in (True, False):
                    mouse([{"type": "btn", "data": {"button": "left", "down": down}}])
            def serial_submit(text):
                start = len(output)
                for byte in text.encode("ascii"):
                    position = len(output)
                    process.stdin.write(bytes([byte]))
                    process.stdin.flush()
                    wait_serial(bytes([byte]), position)
                key("ret")
                return start
            def serial_line(text):
                start = serial_submit(text)
                wait_serial(b"User A [ring 3]$ ", start)
                return bytes(output[start:])

            wait_serial(b"User A shell (ring 3")
            selected = (40, 105, 150)
            background = (24, 54, 76)
            launcher = wait_frame(lambda image_data: pixel(image_data, 50, 105) == selected, "desktop launcher")
            if no_ps2:
                assert pixel(launcher, 40, 415) == (235, 240, 245), "missing mouse fallback notice"
                process.stdin.write(b"j")
                process.stdin.flush()
                wait_frame(lambda image_data: pixel(image_data, 50, 170) == selected, "fallback selection")
                process.stdin.write(b"\n")
                process.stdin.flush()
                wait_frame(lambda image_data: pixel(image_data, 32, 111) == selected, "fallback file browser")
                process.stdin.write(b"l")
                process.stdin.flush()
                wait_frame(lambda image_data: pixel(image_data, 50, 105) == selected, "fallback launcher")
                start = len(output)
                process.stdin.write(b"\x1b")
                process.stdin.flush()
                wait_serial(b"User A [ring 3]$ ", start)
                print("PASS desktop: missing PS/2 controller reports keyboard fallback and returns to shell")
                return
            width, height, _ = launcher
            def move(axis, delta):
                while delta:
                    step = max(-100, min(100, delta))
                    relative(axis, step)
                    delta -= step
            # Overshoot each edge so the test also checks clamping.
            for dx, dy, x, y in ((-width, -height, 0, 0),
                                  (width * 2, 0, width - 1, 0),
                                  (0, height * 2, width - 1, height - 1),
                                  (-width * 2, 0, 0, height - 1)):
                move("x", dx)
                move("y", dy)
                wait_frame(lambda image_data: pixel(image_data, x, y) == (255, 255, 255),
                           f"pointer at ({x}, {y})")
            move("x", 100)
            move("y", 180 - (height - 1))
            original = pixel(launcher, 100, 180)
            wait_frame(lambda image_data: pixel(image_data, 100, 180) == (255, 255, 255), "mouse movement")
            relative("x", 30)
            wait_frame(lambda image_data: pixel(image_data, 130, 180) == (255, 255, 255)
                       and pixel(image_data, 100, 180) == original, "pointer restores background")
            relative("x", -30)
            wait_frame(lambda image_data: pixel(image_data, 100, 180) == (255, 255, 255), "pointer return")
            click()
            wait_frame(lambda image_data: pixel(image_data, 32, 111) == selected, "Files click")
            key("down")
            wait_frame(lambda image_data: pixel(image_data, 32, 135) == selected, "keyboard selection")
            key("ret")
            wait_frame(lambda image_data: pixel(image_data, 32, 111) == background
                       and pixel(image_data, 30, 110) == (235, 240, 245), "welcome file preview")
            key("esc")
            wait_frame(lambda image_data: pixel(image_data, 32, 111) == selected, "preview back")
            key("esc")
            key("esc")
            for _ in range(6):
                key("down")
            wait_frame(lambda image_data: pixel(image_data, 32, 183) == selected
                       and pixel(image_data, 32, 207) == background,
                       "root listing hides inaccessible entries")
            key("l")
            wait_frame(lambda image_data: pixel(image_data, 50, 105) == selected, "launcher return")
            start = len(output)
            key("ret")
            wait_serial(b"User A [ring 3]$ ", start)
            assert b"\r\ndesktop-shell-ok\r\n" in serial_line("echo desktop-shell-ok")
            assert b"Path unavailable" in serial_line("cat /system/private.txt")
            serial_submit("desktop")
            wait_frame(lambda image_data: pixel(image_data, 50, 105) == selected, "desktop reentry")
            for _ in range(3):
                key("down")
            wait_frame(lambda image_data: pixel(image_data, 50, 300) == selected, "shutdown selection")
            key("ret")
            try:
                process.wait(timeout=20)
            except subprocess.TimeoutExpired as error:
                mapping = command("human-monitor-command", {"command-line": "info mtree"})
                raise AssertionError(f"Guest shutdown timed out: {output.decode(errors='replace')} {errors.decode(errors='replace')}\n{mapping}") from error
            assert process.returncode == 0, f"QEMU failed during shutdown: {errors.decode(errors='replace')}"
            print("PASS desktop: startup, pointer movement and click, keyboard navigation, file preview, terminal, permission denial, reentry, guest power-off")
        finally:
            if monitor is not None:
                monitor.close()
            if connection is not None:
                connection.close()
            if process.poll() is None:
                process.terminate()
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=10)
            for thread in threads:
                thread.join(timeout=2)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--qemu", type=Path, default=Path(r"C:\Program Files\qemu\qemu-system-x86_64.exe"))
    parser.add_argument("--image", type=Path, required=True)
    parser.add_argument("--no-ps2", action="store_true")
    args = parser.parse_args()
    run(args.qemu.resolve(), args.image.resolve(), args.no_ps2)


if __name__ == "__main__":
    main()
