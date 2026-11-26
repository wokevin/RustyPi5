#!/usr/bin/env python3
"""Run build, formatting, test, and repository-maintenance actions."""

from __future__ import annotations

import importlib.util
import os
import shlex
import shutil
import subprocess
import sys
from pathlib import Path
from typing import Dict, List, Optional

ROOT = Path(__file__).resolve().parent.parent
_copyright_spec = importlib.util.spec_from_file_location(
    "devtool_copyright", Path(__file__).resolve().parent / "devtool" / "copyright.py"
)
if _copyright_spec is None or _copyright_spec.loader is None:
    raise ImportError("Could not load utils/devtool/copyright.py")
_copyright_module = importlib.util.module_from_spec(_copyright_spec)
_copyright_spec.loader.exec_module(_copyright_module)
copyright_check_files = _copyright_module.copyright_check_files
SUPPORTED_BSPS = ("rpi3", "rpi4")
COMMANDS = (
    "clean",
    "clippy",
    "copyright",
    "diff",
    "fmt",
    "fmt_check",
    "make",
    "make_xtra",
    "misspell",
    "ready_for_publish",
    "ready_for_publish_no_rust",
    "test",
    "test_boot",
    "test_integration",
    "test_unit",
    "update",
)


class CommandFailed(RuntimeError):
    """A subprocess failed while running a requested devtool action."""


def run_checked(
    command: List[str],
    *,
    cwd: Path = ROOT,
    env: Optional[Dict[str, str]] = None,
    stdout: Optional[int] = None,
) -> None:
    print(f"Command: {shlex.join(command)}", file=sys.stderr) if os.environ.get("DEVTOOL_DEBUG") else None
    try:
        result = subprocess.run(command, cwd=cwd, env=env, stdout=stdout, check=False)
    except OSError as error:
        raise CommandFailed(f"Could not run {shlex.join(command)}: {error}") from error
    if result.returncode:
        raise CommandFailed(f"Command failed with exit code {result.returncode}: {shlex.join(command)}")


def git_output(*arguments: str) -> bytes:
    try:
        result = subprocess.run(
            ["git", *arguments], cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False
        )
    except OSError as error:
        raise CommandFailed(f"Could not run git: {error}") from error
    if result.returncode:
        message = result.stderr.decode(errors="replace").strip()
        raise CommandFailed(f"git {' '.join(arguments)} failed: {message}")
    return result.stdout


class TutorialCrate:
    """Run package-level cargo and make actions for one crate directory."""

    def __init__(self, folder: str):
        self.folder = folder

    def tutorial(self) -> bool:
        return bool(self.folder) and self.folder[0].isdigit()

    def _make_command(self) -> List[str]:
        if Path(self.folder).name == "X1_JTAG_boot":
            return ["make", "-f", "JtagMakefile"]
        return ["make"]

    def clean(self) -> None:
        print(f"Cleaning {self.folder}")
        run_checked([*self._make_command(), "clean"], cwd=ROOT / self.folder, stdout=subprocess.DEVNULL)

    def update(self) -> None:
        print(f"\n\nUpdating {self.folder}")
        run_checked(["cargo", "update"], cwd=ROOT / self.folder)

    def clippy(self, bsp: str) -> None:
        self._make_target("Clippy", bsp, "clippy")

    def make(self, bsp: str) -> None:
        self._make_target("Make", bsp)

    def test(self, bsp: str) -> None:
        if self.boot_test():
            self._make_target("Test", bsp, "test")

    def test_boot(self, bsp: str) -> None:
        if self.boot_test():
            self._make_target("Test Boot", bsp, "test_boot")

    def test_unit(self, bsp: str) -> None:
        if self.unit_integration_tests():
            self._make_target("Test Unit", bsp, "test_unit")

    def test_integration(self, bsp: str) -> None:
        if self.unit_integration_tests():
            self._make_target("Test Integration", bsp, "test_integration")

    def _make_target(self, label: str, bsp: str, target: Optional[str] = None) -> None:
        print(f"\n\n{label} {self.folder} - BSP: {bsp}")
        env = os.environ.copy()
        env["BSP"] = bsp
        command = self._make_command()
        if target:
            command.append(target)
        run_checked(command, cwd=ROOT / self.folder, env=env)

    def boot_test(self) -> bool:
        return (ROOT / self.folder / "tests").is_dir() or (ROOT / self.folder / "kernel" / "tests").is_dir()

    def unit_integration_tests(self) -> bool:
        return any((ROOT / self.folder / "kernel" / "tests").glob("00_*.rs"))


class DevTool:
    """Dispatch repository-wide commands to all or selected Cargo crates."""

    def __init__(self, folders: List[str]):
        self.user_supplied_crates = bool(folders)
        self.bsp = os.environ.get("BSP") if os.environ.get("BSP") in SUPPORTED_BSPS else SUPPORTED_BSPS[0]
        if folders:
            selected = sorted(folders)
            for folder in selected:
                manifest = ROOT / folder / "Cargo.toml"
                if not manifest.is_file():
                    raise CommandFailed(f"Crate not found: {folder}/Cargo.toml")
            self.crates = [TutorialCrate(folder.rstrip("/\\")) for folder in selected]
        else:
            manifests = sorted(ROOT.glob("*/Cargo.toml"))
            self.crates = [TutorialCrate(path.parent.relative_to(ROOT).as_posix()) for path in manifests]

    def clean(self) -> None:
        for crate in self.crates:
            crate.clean()

    def update(self) -> None:
        for crate in self.crates:
            crate.update()

    def clippy(self) -> None:
        for crate in self.crates:
            crate.clippy(self.bsp)

    def diff(self) -> None:
        tutorials = [crate.folder for crate in self.crates if crate.tutorial()]
        padding = max((len(folder) for folder in tutorials), default=0)
        for original, updated in zip(tutorials, tutorials[1:]):
            self.diff_pair(original, updated, padding)

    def fmt(self) -> None:
        self.fmt_cargo_rust(check=False)
        print()
        self.fmt_prettier(check=False)

    def fmt_check(self) -> None:
        self.fmt_cargo_rust(check=True)
        print()
        self.fmt_prettier(check=True)

    def make(self) -> None:
        for crate in self.crates:
            crate.make(self.bsp)

    def make_xtra(self) -> None:
        if self.user_supplied_crates:
            return
        print("\n\nMake Xtra stuff")
        for folder in sorted(ROOT.glob("*_uart_chainloader")):
            self.run_update_script(folder)
        self.run_update_script(ROOT / "X1_JTAG_boot")

    def test(self) -> None:
        for crate in self.crates:
            crate.test(self.bsp)

    def test_boot(self) -> None:
        for crate in self.crates:
            crate.test_boot(self.bsp)

    def test_unit(self) -> None:
        for crate in self.crates:
            crate.test_unit(self.bsp)

    def test_integration(self) -> None:
        for crate in self.crates:
            crate.test_integration(self.bsp)

    def copyright(self) -> None:
        if not copyright_check_files(self.copyright_source_files()):
            raise CommandFailed("Copyright check failed")

    def misspell(self) -> None:
        print("Misspell")
        translations = {"README.CN.md", "README.ES.md"}
        files = [path for path in self.tracked_files() if Path(path).name not in translations]
        executable = ROOT / ".vendor" / ("misspell.exe" if os.name == "nt" else "misspell")
        run_checked([str(executable), "-error", *files])

    def ready_for_publish_no_rust(self) -> None:
        self.clean()
        self.fmt()
        self.copyright()
        self.diff()
        self.misspell()
        self.clean()

    def ready_for_publish(self) -> None:
        self.ready_for_publish_no_rust()
        self.make_xtra()
        self.clippy_for("rpi4")
        self.clippy_for("rpi3")
        self.run_for_bsp("test_boot", "rpi3")
        self.run_for_bsp("test_unit", "rpi3")
        self.run_for_bsp("test_integration", "rpi3")
        self.clean()

    def clippy_for(self, bsp: str) -> None:
        for crate in self.crates:
            crate.clippy(bsp)

    def run_for_bsp(self, action: str, bsp: str) -> None:
        for crate in self.crates:
            getattr(crate, action)(bsp)

    def fmt_cargo_rust(self, *, check: bool) -> None:
        for crate in self.crates:
            print(f"Rust cargo fmt {'-- --check ' if check else ''}{crate.folder}")
            command = ["cargo", "fmt"]
            if check:
                command.extend(["--", "--check"])
            run_checked(command, cwd=ROOT / crate.folder)

    def fmt_prettier(self, *, check: bool) -> None:
        command = self.prettier_command()
        command.append("--check" if check else "--write")
        command.extend(crate.folder for crate in self.crates) if self.user_supplied_crates else command.append(".")
        print("Prettier:")
        run_checked(command)

    @staticmethod
    def prettier_command() -> List[str]:
        package = ROOT / "node_modules" / "prettier"
        for entrypoint in (package / "bin" / "prettier.cjs", package / "bin-prettier.js"):
            if entrypoint.is_file():
                return ["node", str(entrypoint)]
        executable = ROOT / "node_modules" / ".bin" / ("prettier.exe" if os.name == "nt" else "prettier")
        if executable.is_file():
            return [str(executable)]
        found = shutil.which("prettier")
        if found and Path(found).suffix.lower() not in {".cmd", ".bat"}:
            return [found]
        if os.name == "nt" and found:
            raise CommandFailed("Cannot safely invoke a Windows Prettier batch wrapper; install the npm package locally")
        return ["prettier"]

    def tracked_files(self) -> List[str]:
        arguments = ["ls-files", "-z"]
        if self.user_supplied_crates:
            arguments.extend(["--", *(crate.folder for crate in self.crates)])
        return [os.fsdecode(name) for name in git_output(*arguments).split(b"\0") if name]

    def copyright_source_files(self) -> List[str]:
        result = []
        for file in self.tracked_files():
            if "build.rs" in file:
                continue
            if "Makefile" in file or "Dockerfile" in file or Path(file).suffix in {".S", ".rs"}:
                if (ROOT / file).is_file():
                    result.append(file)
        return result

    def diff_pair(self, original: str, updated: str, padding: int) -> None:
        original_number = self.tutorial_number(original)
        updated_number = self.tutorial_number(updated)
        if original_number + 1 != updated_number:
            return
        if original_number == 11:
            print(f"Skipping {original}: Too noisy due to change to virtual manifest")
            return
        print(f"Diffing  {original.ljust(padding)} -> {updated}")
        if os.name == "nt":
            shell = shutil.which("pwsh") or shutil.which("powershell")
            if not shell:
                raise CommandFailed("PowerShell is required to generate tutorial differences on Windows")
            run_checked([shell, "-NoProfile", "-File", "utils/diff_tut_folders.ps1", original, updated])
        else:
            run_checked(["bash", "utils/diff_tut_folders.bash", original, updated])

    @staticmethod
    def tutorial_number(folder: str) -> int:
        prefix = folder[:2]
        return int(prefix) if prefix.isdigit() else 0

    @staticmethod
    def run_update_script(folder: Path) -> None:
        run_checked(["bash", "update.sh"], cwd=folder)


def main(argv: Optional[List[str]] = None) -> int:
    arguments = list(sys.argv[1:] if argv is None else argv)
    command = arguments[0] if arguments else None
    if command not in COMMANDS:
        print("Usage: python3 utils/devtool.py COMMAND [optional list of folders]")
        print("\nCommands:")
        for name in COMMANDS:
            print(f"  {name}")
        return 1
    try:
        tool = DevTool(arguments[1:])
        getattr(tool, command)()
    except CommandFailed as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
