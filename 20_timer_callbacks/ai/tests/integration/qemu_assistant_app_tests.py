#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0

"""Exercise the actual assistant desktop against a prepared TinyLlama model disk."""

import argparse
import json
from pathlib import Path
import re
import shutil
import socket
import subprocess
import tempfile
import threading
import time


def run(qemu, boot, model, timeout, cancel, accelerator, edit=False, verify_saved=False, coding_check=False):
    with tempfile.TemporaryDirectory(prefix="rustypi5-assistant-") as temporary:
        work = Path(temporary)
        if edit:
            private_boot = work / "edit-boot.img"
            shutil.copyfile(boot, private_boot)
            boot = private_boot
        firmware = qemu.parent / "share"
        variables = work / "vars.fd"
        screenshot = work / "screen.ppm"
        shutil.copyfile(firmware / "edk2-i386-vars.fd", variables)
        with socket.socket() as reservation:
            reservation.bind(("127.0.0.1", 0))
            port = reservation.getsockname()[1]
        escape = lambda path: str(path).replace(",", ",,")
        cpu = "max" if accelerator == "tcg" else "qemu64"
        accelerator_args = ["-accel", "whpx", "-accel", "tcg"] if accelerator == "auto" else ["-accel", accelerator]
        boot_snapshot = "" if edit else "snapshot=on,"
        command = [str(qemu), "-machine", "pc", "-cpu", cpu, "-smp", "4",
                   "-m", "1536" if model is not None else "512", "-display", "none", "-nic", "none", "-serial", "stdio",
                   "-drive", f"if=pflash,format=raw,unit=0,readonly=on,file={escape(firmware / 'edk2-x86_64-code.fd')}",
                   "-drive", f"if=pflash,format=raw,unit=1,file={escape(variables)}",
                   "-drive", f"if=ide,index=0,format=raw,{boot_snapshot}file={escape(boot)}",
                   "-qmp", f"tcp:127.0.0.1:{port},server=on,wait=off", "-no-shutdown"]
        command.append("-no-reboot")
        command.extend(accelerator_args)
        if model is not None:
            command.extend(["-drive", f"if=ide,index=2,format=raw,snapshot=on,file={escape(model)}"])
        process = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        output = bytearray()
        def collect():
            while True:
                chunk = process.stdout.read(1)
                if not chunk:
                    return
                output.extend(chunk)
        thread = threading.Thread(target=collect, daemon=True)
        thread.start()
        connection = monitor = None
        try:
            deadline = time.monotonic() + 30
            while time.monotonic() < deadline:
                try:
                    connection = socket.create_connection(("127.0.0.1", port), timeout=1)
                    break
                except OSError:
                    if process.poll() is not None:
                        break
                    time.sleep(.1)
            if connection is None:
                raise AssertionError("QMP did not start")
            connection.settimeout(20)
            monitor = connection.makefile("rwb", buffering=0)
            json.loads(monitor.readline())
            def qmp(name, arguments=None):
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
            qmp("qmp_capabilities")
            def frame():
                qmp("screendump", {"filename": str(screenshot)})
                magic, size, maximum, pixels = screenshot.read_bytes().split(b"\n", 3)
                assert magic == b"P6" and maximum == b"255"
                width, height = map(int, size.split())
                assert len(pixels) == width * height * 3
                return width, height, pixels
            def pixel(image, x, y):
                width, _, pixels = image
                position = (y * width + x) * 3
                return tuple(pixels[position:position + 3])
            def wait_for(predicate, seconds, description):
                end = time.monotonic() + seconds
                while time.monotonic() < end:
                    if predicate():
                        return
                    if process.poll() is not None:
                        break
                    time.sleep(.25)
                raise AssertionError(f"Timed out waiting for {description}; serial: {bytes(output).decode(errors='replace')}")
            if model is not None:
                wait_for(lambda: b"QEMU model disk:" in output, 120, "model probe")
            selected = (40, 105, 150)
            wait_for(lambda: pixel(frame(), 50, 105) == selected, 120, "desktop launcher")
            font_path = Path(__file__).resolve().parents[3] / "kernel" / "src" / "bsp" / "_x86" / "video.rs"
            font = {}
            for char, values in re.findall(r"b'([^'\\])' => (?:return )?\[([0-9, ]+)\]", font_path.read_text()):
                font[char] = tuple(map(int, values.split(", ")))
            font[" "] = (0,) * 7
            white = (235, 240, 245)
            muted = (185, 195, 205)
            def matches(image, text, y, start_x=30, color=white):
                for index, char in enumerate(text):
                    rows = font[char]
                    x = start_x + index * 12
                    if any((pixel(image, x + col * 2, y + row * 2) == color) !=
                           bool(bits & (1 << (4 - col)))
                           for row, bits in enumerate(rows[:7]) for col in range(5)):
                        return False
                return True
            def send(byte):
                process.stdin.write(byte)
                process.stdin.flush()
            if edit or verify_saved:
                def shell_line(text):
                    start = len(output)
                    for byte in text.encode("ascii"):
                        position = len(output)
                        send(bytes([byte]))
                        wait_for(lambda: bytes([byte]) in output[position:], 30, "shell input echo")
                    send(b"\n")
                    wait_for(lambda: b"User A [ring 3]$ " in output[start:], 30, "shell command completion")
                    return bytes(output[start:])
                def terminal():
                    start = len(output)
                    send(b"\x1b")
                    wait_for(lambda: b"User A [ring 3]$ " in output[start:], 30, "terminal")
                def open_source():
                    send(b"j")
                    wait_for(lambda: pixel(frame(), 50, 170) == selected, 30, "Files selection")
                    send(b"\n")
                    def select_entry(name):
                        image = frame()
                        row = next((row for row in range(12) if matches(image, name, 112 + row * 24, 38)), None)
                        assert row is not None, f"Missing workspace entry {name}"
                        for index in range(row):
                            send(b"j")
                            wait_for(lambda: pixel(frame(), 32, 111 + (index + 1) * 24) == selected, 30, "file selection")
                        send(b"\n")
                    wait_for(lambda: matches(frame(), "Files", 55), 30, "file browser")
                    select_entry("workspace")
                    wait_for(lambda: matches(frame(), "sample", 112, 38), 30, "workspace listing")
                    select_entry("sample")
                    wait_for(lambda: matches(frame(), "Preview", 55), 30, "source preview")
                def propose():
                    send(b"a")
                    wait_for(lambda: matches(frame(), "Assistant", 55), 30, "file edit request")
                    instruction = "Fix this Rust function to return 2 instead of 1."
                    for index, char in enumerate(instruction):
                        send(char.encode("ascii"))
                        wait_for(lambda: matches(frame(), instruction[:index + 1], 110), 30, "edit instruction")
                    send(b"\n")
                    started = time.monotonic()
                    wait_for(lambda: matches(frame(), "First code block", 55), timeout, "complete code proposal")
                    print(f"Real model proposal ready after {time.monotonic() - started:.1f}s", flush=True)
                    assert matches(frame(), "    2", 134), "Proposal must actually fix the return value"
                    send(b"\t")
                    wait_for(lambda: matches(frame(), "Original", 55), 30, "original file comparison")
                    assert matches(frame(), "fn value() -> u32 { 1 }", 110), "Original source changed before approval"
                    send(b"\n")
                    assert matches(frame(), "Original", 55), "Enter on original must not save"
                    send(b"\t")
                    wait_for(lambda: matches(frame(), "First code block", 55), 30, "proposal comparison")
                terminal()
                if verify_saved:
                    saved = shell_line("cat /home/usera/workspace/sample.rs")
                    assert b"fnvalue()->u32{2}" in re.sub(rb"\s+", b"", saved), saved
                    print("PASS: approved source replacement survived a QEMU power cycle", flush=True)
                    return
                for command in ("mkdir /home/usera/workspace", "mkfile /home/usera/workspace/sample.rs",
                                "writefile /home/usera/workspace/sample.rs fn value() -> u32 { 1 }"):
                    result = shell_line(command)
                    assert b"error" not in result.lower(), result
                send(b"desktop\n")
                wait_for(lambda: pixel(frame(), 50, 105) == selected, 30, "desktop reentry")
                open_source()
                propose()
                send(b"\x1b")
                wait_for(lambda: matches(frame(), "Preview", 55), 30, "discard proposal")
                send(b"l")
                wait_for(lambda: pixel(frame(), 50, 105) == selected, 30, "launcher after discard")
                terminal()
                assert b"fn value() -> u32 { 1 }" in shell_line("cat /home/usera/workspace/sample.rs"), "Discard wrote the file"
                send(b"desktop\n")
                wait_for(lambda: pixel(frame(), 50, 105) == selected, 30, "desktop reentry")
                open_source()
                propose()
                send(b"\n")
                wait_for(lambda: matches(frame(), "Preview", 55), 30, "approved file save")
                assert matches(frame(), "Approved replacement saved", frame()[1] - 30), "Missing save confirmation"
                qmp("quit")
                process.wait(timeout=10)
                thread.join(timeout=2)
                run(qemu, boot, model, timeout, False, accelerator, verify_saved=True)
                print("PASS: selected source, real model fix, original comparison, discard, explicit save and power-cycle persistence", flush=True)
                return
            send(b"j")
            wait_for(lambda: pixel(frame(), 50, 170) == selected, 30, "Files selection")
            send(b"j")
            wait_for(lambda: pixel(frame(), 50, 235) == selected, 30, "Assistant selection")
            send(b"\n")
            wait_for(lambda: matches(frame(), "Assistant", 55), 30, "Assistant app")
            prompt = "Show me a simple text editor." if coding_check else "What is 2 + 2?"
            for index, char in enumerate(prompt):
                send(char.encode("ascii"))
                wait_for(lambda: matches(frame(), prompt[:index + 1], 110), 30, f"prompt prefix {prompt[:index + 1]!r}")
            send(b"\n")
            started = time.monotonic()
            if model is None:
                wait_for(lambda: matches(frame(), "No model configured", 190), 30, "missing model message")
                qmp("human-monitor-command", {"command-line": "sendkey f2 20"})
                wait_for(lambda: matches(frame(), " " * len(prompt), 110), 30, "F2 clears question")
                send(b"\x1b")
                wait_for(lambda: pixel(frame(), 50, 105) == selected, 30, "return to launcher")
                print("PASS: Assistant reports missing model, clears input with F2, and returns to launcher", flush=True)
                return
            wait_for(lambda: matches(frame(), "Generating", 190), 30, "working indicator")
            print("Submitted question; guest is generating", flush=True)
            def sample_cpus():
                addresses = []
                for cpu in range(4):
                    registers = qmp("human-monitor-command", {"command-line": "info registers", "cpu-index": cpu})
                    rip = re.search(r"RIP=([0-9a-f]+)", registers)
                    addresses.append(rip.group(1) if rip else "unknown")
                return addresses
            try:
                wait_for(lambda: matches(frame(), "Question", 214, color=muted), timeout, "prompt token progress")
            except AssertionError as error:
                first = sample_cpus()
                time.sleep(2)
                second = sample_cpus()
                raise AssertionError(f"{error}\nCPU RIP samples: {first}, {second}") from error
            print(f"Prompt progress appeared after {time.monotonic() - started:.1f}s", flush=True)
            if cancel:
                width, height, _ = frame()
                x, y = width // 2, height // 2
                qmp("input-send-event", {"events": [{"type": "rel", "data": {"axis": "x", "value": 25}}]})
                wait_for(lambda: pixel(frame(), x + 25, y) == (255, 255, 255), 20, "pointer movement during inference")
                print("PASS: mouse moved during inference", flush=True)
                cancel_started = time.monotonic()
                send(b"\x1b")
                wait_for(lambda: matches(frame(), "Cancelled", 190), timeout, "cancellation")
                cancel_latency = time.monotonic() - cancel_started
                send(b"\x1b")
                wait_for(lambda: pixel(frame(), 50, 105) == selected, 30, "return to launcher")
                print(f"PASS: model request cancelled {cancel_latency:.1f}s after Escape", flush=True)
                return
            def answer_visible(expected="2 + 2 = 4"):
                image = frame()
                width, height, _ = image
                for y in range(238, height - 20, 24):
                    for x in range(30, width - len(expected) * 12, 12):
                        if matches(image, expected, y, x):
                            return True
                return False
            if coding_check:
                wait_for(lambda: answer_visible("fn main"), timeout, "generated Rust code")
                assert matches(frame(), "Response (unverified", 214, color=muted), "Missing unverified response notice"
                print(f"PASS: editor request produced Rust code after {time.monotonic() - started:.1f}s; correctness is not validated", flush=True)
                return
            try:
                wait_for(answer_visible, timeout, "the rendered answer 2 + 2 = 4")
            except AssertionError as error:
                image = frame()
                status = "still generating" if matches(image, "Generating", 190) else "not showing the working indicator"
                first = sample_cpus()
                time.sleep(2)
                second = sample_cpus()
                raise AssertionError(f"{error}\nScreen state: {status}; CPU RIP samples: {first}, {second}") from error
            print(f"PASS: opened Assistant and rendered 2 + 2 = 4 in {time.monotonic() - started:.1f}s", flush=True)
            wait_for(lambda: not matches(frame(), "Generating", 190), timeout, "first answer completion")
            qmp("human-monitor-command", {"command-line": "sendkey f2 20"})
            wait_for(lambda: matches(frame(), " " * len(prompt), 110), 30, "clear question before next request")
            prompt = "What is Rust?"
            for index, char in enumerate(prompt):
                send(char.encode("ascii"))
                wait_for(lambda: matches(frame(), prompt[:index + 1], 110), 30, f"second prompt prefix {prompt[:index + 1]!r}")
            send(b"\n")
            started = time.monotonic()
            wait_for(lambda: matches(frame(), "Generating", 190), 30, "second request working indicator")
            wait_for(lambda: answer_visible("programming language"), timeout, "Rust explanation in the second answer")
            print(f"PASS: second question rendered a programming language explanation in {time.monotonic() - started:.1f}s", flush=True)
            assert output.count(b"Model ready in RAM:") == 1, "Model should load only once across requests"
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
            thread.join(timeout=2)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", type=Path, default=Path(r"C:\Program Files\qemu\qemu-system-x86_64.exe"))
    parser.add_argument("--boot-image", type=Path, required=True)
    parser.add_argument("--model-image", type=Path)
    parser.add_argument("--timeout", type=int, default=900)
    parser.add_argument("--cancel", action="store_true")
    parser.add_argument("--edit", action="store_true")
    parser.add_argument("--coding-check", action="store_true")
    parser.add_argument("--accelerator", choices=("tcg", "whpx", "auto"), default="tcg")
    args = parser.parse_args()
    if (args.cancel or args.edit or args.coding_check) and args.model_image is None:
        parser.error("--cancel, --edit and --coding-check require --model-image")
    if sum((args.cancel, args.edit, args.coding_check)) > 1:
        parser.error("Choose only one of --cancel, --edit, or --coding-check")
    model = args.model_image.resolve() if args.model_image is not None else None
    run(args.qemu.resolve(), args.boot_image.resolve(), model, args.timeout, args.cancel, args.accelerator, args.edit, coding_check=args.coding_check)


if __name__ == "__main__":
    main()
