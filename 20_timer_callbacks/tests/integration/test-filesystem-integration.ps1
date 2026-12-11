<#
.SYNOPSIS
    Clean-builds and integration-tests the QEMU filesystem on a fresh disposable disk.
.DESCRIPTION
    Runs the disk-image format tests, shared filesystem host tests, and guest QEMU
    tests. A uniquely named test directory is removed after the run. The default
    QEMU disk and any existing test images are not used or modified. Requires
    Python, Rust, QEMU, and the UEFI firmware files shipped with the QEMU install.
#>
[CmdletBinding()]
param(
    [string]$QemuPath
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

if (-not $QemuPath) {
    $qemuCommand = Get-Command qemu-system-x86_64.exe -ErrorAction SilentlyContinue
    if ($qemuCommand) {
        $QemuPath = $qemuCommand.Source
    } else {
        $QemuPath = Join-Path $env:ProgramFiles 'qemu\qemu-system-x86_64.exe'
    }
}
if (-not (Test-Path -LiteralPath $QemuPath -PathType Leaf)) {
    throw "QEMU not found at '$QemuPath'. Install QEMU or pass -QemuPath."
}
$QemuPath = (Resolve-Path -LiteralPath $QemuPath).Path
$python = (Get-Command python -ErrorAction Stop).Source
$rustc = (Get-Command rustc -ErrorAction Stop).Source
& $python -c 'import sys; sys.exit(0 if __debug__ else 1)'
if ($LASTEXITCODE -ne 0) { throw 'Python optimization is enabled; tests require assertions.' }
$testName = 'integration-' + [Guid]::NewGuid().ToString('N')
$project = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..')).Path
$target = Join-Path $project 'target'
New-Item -ItemType Directory -Force -Path $target | Out-Null
$target = (Resolve-Path -LiteralPath $target).Path
$testDir = Join-Path $target "qemu-test-$testName"
if (Test-Path -LiteralPath $testDir) { throw "Test directory already exists: $testDir" }
New-Item -ItemType Directory -Path $testDir | Out-Null
$testDir = (Resolve-Path -LiteralPath $testDir).Path
$image = Join-Path $testDir 'rustypi5-test.img'
$testBinary = Join-Path $testDir 'filesystem-tests.exe'
$oldTestImage = [Environment]::GetEnvironmentVariable('RUSTYPI5_TEST_IMAGE', 'Process')
$oldBytecode = [Environment]::GetEnvironmentVariable('PYTHONDONTWRITEBYTECODE', 'Process')

Push-Location $project
try {
    $env:PYTHONDONTWRITEBYTECODE = '1'
    Write-Host 'Building guest and creating fresh disposable disk...'
    & (Join-Path $project 'run-qemu.ps1') -TestName $testName -QemuPath $QemuPath -PrepareOnly -Terminal -NoModel
    Write-Host 'Running disk-image format tests...'
    & $python -m unittest discover -s $PSScriptRoot -p test_disk_image.py -v
    if ($LASTEXITCODE -ne 0) { throw 'Disk-image format tests failed.' }
    Write-Host 'Building and running filesystem host tests...'
    & $rustc --edition=2021 --test (Join-Path $PSScriptRoot 'filesystem_tests.rs') -o $testBinary
    if ($LASTEXITCODE -ne 0) { throw 'Filesystem host test compilation failed.' }
    $env:RUSTYPI5_TEST_IMAGE = $image
    & $testBinary
    if ($LASTEXITCODE -ne 0) { throw 'Filesystem host tests failed.' }
    Write-Host 'Running QEMU filesystem integration tests...'
    & $python (Join-Path $PSScriptRoot 'mkdir_qemu_tests.py') --qemu $QemuPath --image $image
    if ($LASTEXITCODE -ne 0) { throw 'QEMU filesystem integration tests failed.' }
    Write-Host 'PASS: filesystem integration suite'
}
finally {
    Pop-Location
    [Environment]::SetEnvironmentVariable('RUSTYPI5_TEST_IMAGE', $oldTestImage, 'Process')
    [Environment]::SetEnvironmentVariable('PYTHONDONTWRITEBYTECODE', $oldBytecode, 'Process')
    if (Test-Path -LiteralPath $testDir) {
        $resolved = (Resolve-Path -LiteralPath $testDir).Path
        if ($resolved -ne $testDir -or (Split-Path -Parent $resolved) -ne $target) {
            throw "Refusing to remove unexpected test directory: $resolved"
        }
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
