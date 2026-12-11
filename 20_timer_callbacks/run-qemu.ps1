<#
.SYNOPSIS
    Clean-builds and boots the x86_64 kernel with networking off or an isolated host-only test peer.
.DESCRIPTION
    Uses bsp_qemu_x86 and the existing UEFI shim. Python 3 is required.
    Graphical launches start on the desktop by default. -Terminal starts at
    the shell instead; -Headless also starts at the shell. Select Terminal in
    the desktop launcher or press Esc to return to the shell.
    By default, creates and reuses a disposable test disk under target, with
    persistent guest writes and isolated build output, firmware and logs.
    Journal-enabled disks support file and directory creation and deletion,
    truncate, and writefile/append with a 6 KiB final file limit.
    -UseExistingDisk instead uses rustypi5.img with QEMU snapshot protection.
    -CreateDisk refuses an existing image.
    Interactive graphical boots open a Windows file picker for a .gguf or
    prepared GPT model .img. -ModelImage specifies one directly and -NoModel
    disables it. -SelectModel explicitly opens the picker. A selected .gguf is
    copied to a new image under target. For noninteractive desktop preparation,
    the prepared TinyLlama image is used if no model option is specified.
    The guest probes the image read-only and QEMU uses a temporary snapshot. The Assistant currently supports
    only the matching TinyLlama model and tokenizer merge sidecar, not arbitrary GGUFs.
    Model boots use 1536 MiB RAM and retain up to 640 MiB of model bytes in RAM.
    -Accelerator Auto prefers Windows hardware acceleration (WHPX); QEMU reports
    initialization failures and falls back to software emulation (TCG).
    -Accelerator WHPX requires hardware acceleration; -Accelerator TCG forces
    slower software emulation. WHPX uses qemu64 to avoid unsupported nested VMX.
    Defaults to four virtual CPUs: the detected boot CPU is reserved for kernel
    services. At least one online secondary CPU is required for the user shell.
.EXAMPLE
    .\run-qemu.ps1
.EXAMPLE
    .\run-qemu.ps1 -TestName another-test
.EXAMPLE
    .\run-qemu.ps1 -NetworkMode HostOnly
    # The launcher starts a loopback-only Ethernet echo peer; there is no WAN backend.
    # Loopback sockets are not authenticated, so the local host must be trusted.
#>
[CmdletBinding()]
param(
    [string]$QemuPath,
    [ValidateRange(1, 64)]
    [int]$Smp = 4,
    [ValidateSet("Off", "HostOnly")]
    [string]$NetworkMode = "Off",
    [ValidateSet("Auto", "WHPX", "TCG")]
    [string]$Accelerator = "Auto",
    [switch]$Headless,
    [switch]$Desktop,
    [switch]$Terminal,
    [switch]$PrepareOnly,
    [switch]$CreateDisk,
    [ValidatePattern('^[A-Za-z0-9_-]+$')]
    [string]$TestName,
    [switch]$PersistentTestDisk,
    [switch]$UseExistingDisk,
    [string]$ModelImage,
    [switch]$SelectModel,
    [switch]$NoModel
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

if ($Desktop -and ($Headless -or $Terminal)) {
    throw "-Desktop cannot be combined with -Headless or -Terminal."
}
$startDesktop = -not $Headless -and -not $Terminal
if (($NoModel -and ($SelectModel -or $ModelImage)) -or ($SelectModel -and $ModelImage)) {
    throw "Choose only one of -NoModel, -SelectModel, or -ModelImage."
}
$defaultModel = Join-Path $PSScriptRoot "target\qemu-model-chat-20261208.img"
if (-not $NoModel -and -not $ModelImage -and -not $SelectModel -and -not $Headless) {
    if (-not $PrepareOnly) {
        $SelectModel = $true
    } elseif ($startDesktop) {
        if (-not (Test-Path -LiteralPath $defaultModel -PathType Leaf)) {
            throw "Default model image not found at '$defaultModel'. Supply -ModelImage or use -NoModel."
        }
        $ModelImage = $defaultModel
    }
}
if ($SelectModel) {
    if ($Headless -or $PrepareOnly) { throw "-SelectModel requires an interactive desktop launch." }
    Add-Type -AssemblyName System.Windows.Forms
    $picker = New-Object System.Windows.Forms.OpenFileDialog
    try {
        $picker.Title = "Select the supported TinyLlama GGUF or prepared model image"
        $picker.Filter = "Model files (*.gguf;*.img)|*.gguf;*.img|GGUF models (*.gguf)|*.gguf|Prepared images (*.img)|*.img"
        if (Test-Path -LiteralPath $defaultModel -PathType Leaf) {
            $picker.InitialDirectory = Split-Path -Parent $defaultModel
            $picker.FileName = Split-Path -Leaf $defaultModel
        } else {
            $picker.InitialDirectory = Join-Path $PSScriptRoot "ai\models"
        }
        $picker.CheckFileExists = $true
        if ($picker.ShowDialog() -ne [System.Windows.Forms.DialogResult]::OK) {
            throw "Model selection cancelled; use -NoModel to launch without a model."
        }
        $ModelImage = $picker.FileName
    } finally { $picker.Dispose() }
}
if ($ModelImage) {
    if (-not (Test-Path -LiteralPath $ModelImage -PathType Leaf)) {
        throw "Model image not found: $ModelImage"
    }
    if ($ModelImage.StartsWith('\\.\') -or $ModelImage.StartsWith('\\?\')) {
        throw "Model must be a regular file, not a device."
    }
    $modelFile = Get-Item -LiteralPath $ModelImage -Force
    if (($modelFile.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        ($modelFile.Extension -ine ".img" -and $modelFile.Extension -ine ".gguf")) {
        throw "Model must be a regular .gguf or .img file, not a link or device."
    }
    $ModelImage = $modelFile.FullName
    if ($modelFile.Extension -ieq ".gguf") {
        if ($modelFile.Length -gt 640MB) { throw "Model exceeds the guest's 640 MiB resident memory limit." }
        $modelDir = Join-Path $PSScriptRoot "target"
        New-Item -ItemType Directory -Path $modelDir -Force | Out-Null
        $newImage = Join-Path $modelDir ("selected-model-" + [guid]::NewGuid().ToString("N") + ".img")
        $imageTool = Join-Path $PSScriptRoot "tools\create_model_partition_image.py"
        $pythonCommand = (Get-Command python -ErrorAction Stop).Source
        Write-Host "Creating a new model image at $newImage (the model file is read-only)."
        & $pythonCommand -B $imageTool $ModelImage $newImage
        if ($LASTEXITCODE -ne 0) { throw "Model image creation failed; if created, inspect the partial file at '$newImage'." }
        $ModelImage = $newImage
    }
}

if (-not $QemuPath) {
    $qemuCommand = Get-Command qemu-system-x86_64.exe -ErrorAction SilentlyContinue
    if ($qemuCommand) {
        $QemuPath = $qemuCommand.Source
    }
    else {
        $QemuPath = Join-Path $env:ProgramFiles "qemu\qemu-system-x86_64.exe"
    }
}
if (-not (Test-Path -LiteralPath $QemuPath -PathType Leaf)) {
    throw "QEMU not found at '$QemuPath'. Install QEMU for Windows or pass -QemuPath <full executable path>."
}
$QemuPath = (Resolve-Path -LiteralPath $QemuPath).Path
$firmwareDir = Join-Path (Split-Path -Parent $QemuPath) "share"
$firmwareCode = Join-Path $firmwareDir "edk2-x86_64-code.fd"
$firmwareTemplate = Join-Path $firmwareDir "edk2-i386-vars.fd"
foreach ($file in @($firmwareCode, $firmwareTemplate)) {
    if (-not (Test-Path -LiteralPath $file -PathType Leaf)) {
        throw "Missing QEMU UEFI firmware: $file. Install the QEMU EDK2 firmware files alongside QEMU."
    }
}

$repoRoot = (Resolve-Path "$PSScriptRoot\..").Path
$shimDir = Join-Path $repoRoot "Shims\hyperv-shim"
$kernelDir = Join-Path $PSScriptRoot "kernel"
if ($UseExistingDisk -and ($TestName -or $PersistentTestDisk)) {
    throw "-UseExistingDisk cannot be combined with test disk options."
}
$runDir = Join-Path $PSScriptRoot "target\qemu-x86_64"
$diskImage = Join-Path $PSScriptRoot "rustypi5.img"
if (-not $UseExistingDisk) {
    if (-not $TestName) { $TestName = "default" }
    $runDir = Join-Path $PSScriptRoot "target\qemu-test-$TestName"
    $diskImage = Join-Path $runDir "rustypi5-test.img"
}
if ($ModelImage -and (Test-Path -LiteralPath $diskImage -PathType Leaf) -and
    $ModelImage -ieq (Resolve-Path -LiteralPath $diskImage).Path) {
    throw "Model image must be separate from the boot disk."
}
$shimTarget = Join-Path $runDir "shim"
$kernelTarget = Join-Path $runDir "kernel"
$shimEfi = Join-Path $shimTarget "x86_64-unknown-uefi\debug\hyperv-shim.efi"
$kernelElf = Join-Path $kernelTarget "x86_64-unknown-none\release\RustyPi5"
$diskTool = Join-Path $PSScriptRoot "tools\disk_image.py"
$hostPeer = Join-Path $PSScriptRoot "tools\network_host_peer.py"
$firmwareVars = Join-Path $runDir "OVMF_VARS.fd"
$serialLog = Join-Path $runDir "serial.log"
$qemuLog = Join-Path $runDir "qemu.log"
$packetCapture = Join-Path $runDir "network.pcap"
$python = (Get-Command python -ErrorAction Stop).Source
$null = Get-Command cargo -ErrorAction Stop
New-Item -ItemType Directory -Path $runDir -Force | Out-Null
$runtimeLock = $null
$process = $null
$processStarted = $false
$peerProcess = $null
$peerStarted = $false
$savedRustFlags = $env:RUSTFLAGS
$savedEncodedRustFlags = $env:CARGO_ENCODED_RUSTFLAGS
try {
# The persistent lock file is deliberately retained: deleting it after closing creates a race
# with another launcher acquiring it. Only an exclusively held handle denotes ownership.
$runtimeLock = [IO.File]::Open((Join-Path $runDir "launcher.lock"),
    [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
if (Test-Path -LiteralPath $diskImage) {
    $diskCheck = [IO.File]::Open($diskImage, [IO.FileMode]::Open, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
    $diskCheck.Dispose()
}
if ($CreateDisk -and (Test-Path -LiteralPath $diskImage)) {
    throw "Disk already exists: $diskImage. -CreateDisk never overwrites an image."
}
if (-not (Test-Path -LiteralPath $diskImage -PathType Leaf)) {
    if ($UseExistingDisk -and -not $CreateDisk) {
        throw "Disk not found: $diskImage. Use -CreateDisk to explicitly create it."
    }
    $CreateDisk = $true
}
if ($NetworkMode -eq "HostOnly" -and -not (Test-Path -LiteralPath $hostPeer -PathType Leaf)) {
    throw "Host-only network peer not found: $hostPeer"
}

try {
        Remove-Item Env:\RUSTFLAGS -ErrorAction SilentlyContinue
        Remove-Item Env:\CARGO_ENCODED_RUSTFLAGS -ErrorAction SilentlyContinue
        Write-Host "Building UEFI shim..." -ForegroundColor Cyan
        Push-Location $shimDir
        try {
            Write-Host "Cleaning UEFI shim build artifacts..." -ForegroundColor Cyan
            cargo clean --target-dir $shimTarget
            if ($LASTEXITCODE -ne 0) { throw "UEFI shim clean failed." }

            cargo build --features qemu --target x86_64-unknown-uefi --target-dir $shimTarget `
                -Z build-std=core,alloc,compiler_builtins
            if ($LASTEXITCODE -ne 0) { throw "UEFI shim build failed." }
        }
        finally { Pop-Location }

        Write-Host "Building x86_64 kernel (bsp_qemu_x86)..." -ForegroundColor Cyan
        # Rust's generated jump tables otherwise live in supervisor-only rodata.
        $kernelFlags = @(
            "-C", "relocation-model=static",
            "-C", "llvm-args=--min-jump-table-entries=1000000",
            "-C", "link-arg=-no-pie",
            "-C", "link-arg=--entry=_start",
            "-C", "link-arg=--no-gc-sections",
            "-C", "link-arg=--defsym=__kernel_load_addr=0x2000000",
            "-C", "link-arg=-T$kernelDir\hyperv_x86.ld"
        )
        $env:CARGO_ENCODED_RUSTFLAGS = $kernelFlags -join [char]0x1F
        Push-Location $kernelDir
        try {
            Write-Host "Cleaning x86_64 kernel build artifacts..." -ForegroundColor Cyan
            cargo clean --target-dir $kernelTarget
            if ($LASTEXITCODE -ne 0) { throw "Kernel clean failed." }

            $kernelFeatures = "bsp_qemu_x86"
            if ($startDesktop) { $kernelFeatures += ",qemu_desktop_start" }
            if ($ModelImage) { $kernelFeatures += ",qemu_model_probe" }
            cargo build --release --no-default-features --features $kernelFeatures `
                --target x86_64-unknown-none --target-dir $kernelTarget `
                -Z build-std=core,alloc,compiler_builtins
            if ($LASTEXITCODE -ne 0) { throw "Kernel build failed." }
        }
        finally { Pop-Location }
    }
    finally {
        $env:RUSTFLAGS = $savedRustFlags
        $env:CARGO_ENCODED_RUSTFLAGS = $savedEncodedRustFlags
    }

foreach ($file in @($shimEfi, $kernelElf)) {
    if (-not (Test-Path -LiteralPath $file -PathType Leaf)) {
        throw "Clean build did not produce the required artifact: $file"
    }
}
New-Item -ItemType Directory -Path $runDir -Force | Out-Null
$diskOperation = "update-boot"
if ($CreateDisk) { $diskOperation = "create" }
if (Test-Path -LiteralPath $diskImage) {
    $diskCheck = [IO.File]::Open($diskImage, [IO.FileMode]::Open, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
    $diskCheck.Dispose()
}
$diskArgs = @($diskOperation, $diskImage, '--shim', $shimEfi, '--kernel', $kernelElf)
if (-not $UseExistingDisk) { $diskArgs += '--enable-journal' }
& $python $diskTool @diskArgs
if ($LASTEXITCODE -ne 0) { throw "Disk preparation failed. Root partition was not reformatted." }
if (-not (Test-Path -LiteralPath $firmwareVars)) {
    Copy-Item -LiteralPath $firmwareTemplate -Destination $firmwareVars
}

$hostPort = 0
if ($NetworkMode -eq "HostOnly" -and -not $PrepareOnly) {
    $peerInfo = New-Object Diagnostics.ProcessStartInfo
    $peerInfo.FileName = $python
    $peerInfo.Arguments = '"' + ($hostPeer -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"'
    $peerInfo.UseShellExecute = $false
    $peerInfo.RedirectStandardOutput = $true
    $peerProcess = New-Object Diagnostics.Process
    $peerProcess.StartInfo = $peerInfo
    $peerStarted = $peerProcess.Start()
    if (-not $peerStarted) { throw "Could not start the host-only network peer." }
    $portRead = $peerProcess.StandardOutput.ReadLineAsync()
    if (-not $portRead.Wait(10000)) { throw "Host-only network peer did not become ready." }
    if (-not [int]::TryParse($portRead.Result, [ref]$hostPort) -or $hostPort -lt 1 -or $hostPort -gt 65535 -or $peerProcess.HasExited) {
        throw "Host-only network peer failed to bind a loopback port."
    }
}

# QEMU's key/value option parser requires literal commas in paths to be doubled.
switch ($NetworkMode) {
    "Off" { $networkArgs = @("-nic", "none") }
    "HostOnly" {
        $networkArgs = @("-netdev", "socket,id=net0,connect=127.0.0.1:$hostPort")
    }
}
if ($NetworkMode -ne "Off") {
    $networkArgs += @(
        "-device", "e1000,netdev=net0,mac=52:54:00:12:34:56,addr=3",
        "-object", "filter-dump,id=capture0,netdev=net0,file=$($packetCapture.Replace(',', ',,'))"
    )
}
$diskSnapshot = ""
if ($UseExistingDisk) { $diskSnapshot = "snapshot=on," }
$memoryMiB = 512
if ($ModelImage) { $memoryMiB = 1536 }
$guestCpu = "qemu64"
switch ($Accelerator) {
    "Auto" { $acceleratorArgs = @("-accel", "whpx", "-accel", "tcg") }
    "WHPX" { $acceleratorArgs = @("-accel", "whpx") }
    "TCG" { $acceleratorArgs = @("-accel", "tcg"); $guestCpu = "max" }
}
$qemuArgs = @(
    "-name", "RustyPi5-QEMU",
    "-machine", "pc",
    "-cpu", $guestCpu,
    "-smp", "$Smp,sockets=1,cores=$Smp,threads=1",
    "-m", "$memoryMiB",
    "-rtc", "base=utc",
    "-drive", "if=pflash,format=raw,unit=0,readonly=on,file=$($firmwareCode.Replace(',', ',,'))",
    "-drive", "if=pflash,format=raw,unit=1,file=$($firmwareVars.Replace(',', ',,'))",
    "-drive", "if=ide,index=0,media=disk,format=raw,${diskSnapshot}file=$($diskImage.Replace(',', ',,'))",
    "-boot", "order=c,menu=off",
    "-chardev", "stdio,id=com1,signal=off,logfile=$($serialLog.Replace(',', ',,'))",
    "-serial", "chardev:com1",
    "-monitor", "none",
    "-no-reboot",
    "-d", "guest_errors,cpu_reset",
    "-D", $qemuLog
)
$qemuArgs += $acceleratorArgs
$qemuArgs += $networkArgs
if ($ModelImage) {
    $qemuArgs += @("-drive", "if=ide,index=2,media=disk,format=raw,snapshot=on,file=$($ModelImage.Replace(',', ',,'))")
}
if ($Headless) { $qemuArgs += @("-display", "none") }

Write-Host "QEMU: x86_64 / accelerator=$Accelerator / $Smp CPU(s) / $memoryMiB MiB / network=$NetworkMode" -ForegroundColor Cyan
if ($startDesktop) {
    Write-Host "Starting on the desktop; choose Terminal or press Esc for the shell."
    Write-Host "In the QEMU window, Ctrl+Alt+G toggles mouse and keyboard capture."
} else { Write-Host "Starting at the terminal." }
if ($Accelerator -eq "Auto") {
    Write-Host "Trying WHPX hardware acceleration; QEMU reports failures before falling back to slower TCG."
}
if ($NetworkMode -eq "HostOnly") {
    Write-Host "Host-only echo peer; no NAT, bridge, external firewall or port forwarding."
    Write-Host "In the guest: net status; udp 10.0.2.2 8081 hello"
}
if ($NetworkMode -ne "Off") {
    Write-Host "RustyPi5 kernel firewall: default deny; UDP 10.0.2.15:49152 -> 10.0.2.2:8081 only."
}
Write-Host "Disk: $diskImage"
if (-not $UseExistingDisk) { Write-Host "Persistent writes enabled for this disposable test disk." }
if ($ModelImage) { Write-Host "Model image: $ModelImage (snapshot protected, guest read-only)" }
Write-Host "Serial: $serialLog"
Write-Host "Diagnostics: $qemuLog"
if ($NetworkMode -ne "Off") { Write-Host "Packets: $packetCapture (overwritten each run)" }
if ($PrepareOnly) {
    Write-Host "Prepared boot files; QEMU not started (-PrepareOnly)."
    return
}
Write-Host "Choose Shut down on the desktop for guest power-off. Closing the window or pressing Ctrl+C is a forced stop."
$startInfo = New-Object Diagnostics.ProcessStartInfo
$startInfo.FileName = $QemuPath
$startInfo.UseShellExecute = $false
# Quote each argv element using Windows CRT rules; preserve paths containing spaces.
$startInfo.Arguments = ($qemuArgs | ForEach-Object {
    '"' + ($_ -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"'
}) -join ' '
$process = New-Object Diagnostics.Process
$process.StartInfo = $startInfo
$processStarted = $process.Start()
if (-not $processStarted) { throw "Could not start QEMU." }
$peerExitReported = $false
while (-not $process.WaitForExit(250)) {
    if ($peerStarted -and -not $peerExitReported -and $peerProcess.HasExited) {
        Write-Warning "Host-only network peer exited with code $($peerProcess.ExitCode); guest requests may time out."
        $peerExitReported = $true
    }
}
if ($process.ExitCode -ne 0) {
    throw "QEMU exited with code $($process.ExitCode). See $qemuLog and the terminal output."
}
}
finally {
    try {
        if ($null -ne $process) {
            try {
                if ($processStarted -and -not $process.HasExited) {
                    $process.Kill()
                    if (-not $process.WaitForExit(10000)) { throw "Owned QEMU process did not stop." }
                }
            }
            finally { $process.Dispose() }
        }
    }
    finally {
        try {
            if ($null -ne $peerProcess) {
                try {
                    if ($peerStarted -and -not $peerProcess.HasExited) {
                        $peerProcess.Kill()
                        if (-not $peerProcess.WaitForExit(10000)) { throw "Owned host-only peer did not stop." }
                    }
                }
                finally { $peerProcess.Dispose() }
            }
        }
        finally {
            $env:RUSTFLAGS = $savedRustFlags
            $env:CARGO_ENCODED_RUSTFLAGS = $savedEncodedRustFlags
            if ($null -ne $runtimeLock) { $runtimeLock.Dispose() }
        }
    }
}
