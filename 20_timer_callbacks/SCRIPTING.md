# QEMU shell scripting

The QEMU x86 demo shell has a small C-style interpreter. It runs in the shell's
existing ring-3 address space on a user-eligible CPU, not on reserved CPU 0.
It is not a C compiler, a separate process, or an async executor.

The QEMU framebuffer console uses 12-by-20-pixel character cells, including
space for lowercase descenders and a gap between lines. Serial terminals use
their own fonts and layout.

## Interactive scripts

Type `script`, enter one line at each `script>` prompt, then enter `.end` on a
line by itself to execute. `.cancel` discards the input without executing it.

```text
User A [ring 3]$ script
script> let count = 0;
script> while (count < 3) {
script>   print(count);
script>   count = count + 1;
script> }
script> .end
0
1
2
User A [ring 3]$
```

This works without any disk changes. Each invocation starts with fresh variables.
An error stops the script and reports its line and category; previous output is
not rolled back. Script input itself must be at most 4096 bytes, with at most
126 characters per interactive line. Input that exceeds a limit is discarded.

## Desktop selected-file editing

The QEMU desktop Assistant can propose a replacement for an explicitly selected
small ASCII file. This is separate from the shell request collector below.
Boot with `run-qemu.ps1`; graphical launches open the desktop by default. Choose
Terminal or press Esc to reach the shell; `-Terminal` starts there instead and
`-Headless` also starts at the shell. Graphical launches open a model picker,
with the prepared TinyLlama image suggested if present. To bypass the picker,
pass `-ModelImage <model.gguf-or-prepared-image.img>` or `-NoModel`.
`-SelectModel` explicitly opens the picker. Noninteractive desktop preparation
uses the prepared TinyLlama image if no model option is supplied. GGUF selections
create a new persistent image in `target`. Only the matching TinyLlama model and
bundled merge sidecar are currently supported, not arbitrary GGUFs.
Inference runs inside the guest. The launcher prefers WHPX hardware acceleration
on Windows. No host inference service or host repository access is involved.
Ordinary Assistant requests include RustyPi5 bare-metal coding guidance and can
generate up to 256 reply tokens within a 512-token context; a limit warning means
the answer may be incomplete. TinyLlama can ignore that guidance and invent APIs
or use unsupported `std` code. Output is unverified and is not compiled or run.

Create `/home/usera/workspace` and a source file using the guest terminal's
`mkdir`, `mkfile`, and `writefile` commands. In **Files**, open that file and press
**A**, enter an editing instruction, and press **Enter**. A complete first fenced
code block becomes the proposed replacement; explanatory text and additional
examples are excluded. **Tab** switches between the original and proposed file.
**Enter** on the proposal saves those reviewed bytes; **Esc** discards them.
Enter while viewing the original does not save. Save rechecks the original bytes
under the filesystem session lock, then uses the existing journaled replacement
path. Write failures are shown, and a failed metadata commit requires reboot and
journal recovery. An approved save is not a successful compile or Git commit.

This initial path accepts files of 1 to 192 bytes, a printable instruction up to
192 bytes, and a combined request up to 512 bytes. Inference has a total
512-token context, including up to 64 generated proposal tokens; requests that do not fit
report an error rather than silently dropping source text. Generation stops at
the first complete file block. Missing/incomplete blocks, cancellation and errors
cannot open the save screen. Model output can still be incorrect: review is
required, and there is no compiler or automated validation in the guest yet.

File selection and saving are confined to `/home/usera/workspace/`; empty, dot,
parent, backslash, and `kernel`, `boot`, `Shims`, or `.git` path components are
rejected (protected names are case-insensitive). These are application-level
restrictions, not a general kernel-code sandbox or an authenticated administrator
approval boundary. Files must be explicitly created in the guest; repository
import, multi-file edits, guest Git, automatic tools, and Pi hardware support are
not implemented by this workflow. The prototype activity log below does not
record these desktop actions and is not an enforced audit boundary.

The focused checks run from `20_timer_callbacks`:

```powershell
rustc --edition=2021 --test .\ai\tests\assistant_file_proposal_tests.rs -o .\target\assistant-file-proposal-tests.exe
.\target\assistant-file-proposal-tests.exe
.\run-qemu.ps1 -Desktop -PrepareOnly -TestName assistant-edit -ModelImage <prepared-model.img>
python -B .\ai\tests\integration\qemu_assistant_app_tests.py --boot-image .\target\qemu-test-assistant-edit\rustypi5-test.img --model-image <prepared-model.img> --accelerator auto --timeout 150 --edit
```

The guest check uses a private disposable image copy, asks the actual model to
fix a small Rust function, verifies discard versus approval, and checks saved
bytes after a QEMU power cycle. It does not compile the proposed Rust code.

## Agent request prototype

The QEMU x86 standard shell supports `agent add <text>` to append a request
line, `agent review` to display the request, and `agent clear` to discard it.
`agent ask <text>` gives a canned response, reports inference unavailable, and
does not save the question; it cannot yet answer. There is no separate agent
shell. Ordinary shell commands remain available between agent commands. Input is printable ASCII, limited to 2048 bytes total,
including two newline bytes per line; the standard shell input limit also
applies. A rejected line leaves the request unchanged. Requests are session-only;
clearing or leaving is not a guarantee of secure memory erasure.

This is a request collector, **not an AI conversation or a proposal generator**.
No model, compiler, request persistence, approval, or installation is implemented,
and no code is generated or executed. It does not enforce kernel or boot protection.
The request state is separate from the terminal adapter, but a model/workflow
backend, a CLI discussion, and eventually a GUI are future work. The end goal is
on-device Pi 5 operation; this prototype currently
runs only in the QEMU x86 demo, not on Raspberry Pi hardware.

### Activity log

The QEMU prototype records request-add, capacity rejection, review, clear, and
unavailable-question outcomes in daily UTC files named
`/home/usera/agent-YYYY-MM-DD.log`. Use `date` to see the UTC clock and, for
example, `cat /home/usera/agent-2024-02-29.log` to read a day's log. A file is
created at its first event and persists on the demo disk. Entries include the
UTC time, but not request or question text. Invalid syntax and console input
rejected before the agent command are not recorded. If logging fails, the action
result is still shown and the shell warns that the event was not confirmed
recorded. A failed commit may be recovered on reboot; the warning is not proof
of loss.

The date comes from QEMU's PC RTC, configured as UTC by the launcher. It is
host-provided, not authenticated or synchronized by RustyPi5, so a wrong host
clock, a VM configured with local time, or a clock adjustment can produce wrong
or nonmonotonic dates. An invalid or unstable RTC produces an error rather than
an invented date. This is not yet a Raspberry Pi clock driver. Each file is
limited to 6 KiB and reports when full; every append consumes unreclaimed
copy-on-write blocks. A new date uses a new file, but there is no size rotation
or retention policy. The demo user can edit or delete files and submit event
codes; this is not tamper-proof, authenticated, complete, or a security audit.
Future model, build, approval, and installation actions do not exist yet and
must be integrated with a protected logging boundary when implemented.

AI-specific code is grouped under `ai/`: the `model-format` and `model-compute`
libraries, the filesystem-backed model source, and the request-only agent shell
prototype. Kernel syscall dispatch and filesystem activity-log plumbing remain in
their respective OS subsystems because they serve as shared boundaries.

The `model-format` library can inspect bounded GGUF v3 metadata and tensor
descriptors without allocation. Its host example can inspect a model
file (or a prefix containing the metadata and tensor directory). An experimental
Pi 5 opt-in probe can read the metadata of `/home/usera/model.gguf` from a
read-only RustyPi5FS mount; see `FILESYSTEM.md` for its hardware and confirmation
requirements. It does not load a model for execution. Descriptor inspection
checks names, dimensions, and alignment, not tensor types, byte sizes, overlap,
weights, model completeness, or compatibility. It cannot run inference, and a
successful inspection is not model validation. To test it from
`20_timer_callbacks`:

```powershell
cargo test --offline -p model-format
cargo run --offline -p model-format --example inspect-model -- <path-to-gguf>
```

The reader limits header and directory data to 64 MiB, one million metadata
values and tensor descriptors, four nested arrays, 255-byte keys, 256-byte selected
name and architecture fields, and 64-byte tensor names. It assumes little-endian
GGUF v3. `model-format::inspect_llama` now provides a strict metadata gate for the
`llama` architecture: it requires the hidden, feed-forward, block, head and context
dimensions, RoPE base, RMS epsilon, and all three tokenizer arrays. It rejects
inconsistent head dimensions and streams tokenizer entries in the same pass.
`inspect_llama_tensors` then requires the core Llama tensor inventory, exact
embedding/GQA/MLP shapes, F32/F16 norm vectors, and Q4_0/Q8_0 matrices; tied output
embeddings are allowed. Unknown or extra tensor names are rejected by this initial
profile. This checks descriptors only—not tensor extents, overlap, checksums, or
weight contents—and no Llama inference runtime exists yet.

The optional `model-format::inspect_tokenizer` path streams GGUF token strings,
scores and token types by token ID, including from the existing partition source,
without loading the entire vocabulary. It requires all three arrays to have equal,
nonzero lengths and limits each UTF-8 token to 1024 bytes. Callbacks can have
received entries before a later error; direct callback consumers must discard
partial results. `model-compute::sentencepiece::VocabularyStorage` copies the
arrays into caller-owned bounded slot and text buffers, and exposes entries only
after complete validation. The unigram tokenizer can then encode text, prepending
the `▁` marker and mapping ASCII spaces to that marker. Unicode normalization,
byte fallback, special-token policy, and model-specific pre-tokenization remain
unsupported, so this is not yet a complete production SentencePiece implementation
or connected to `agent ask`. The tokenizer has no allocator dependency; callers
also provide trie, normalization, DP, and output buffers. Host tests exercise
bounded GGUF extraction through text tokenization, and the library is checked for
the bare-metal ARM target.

The `model-compute` library provides scalar matrix-vector multiplication for
GGML Q4_0 and Q8_0 blocks, allocation-free RMS normalization with per-element
weights, max-subtracted softmax, and a single-query scaled dot-product attention
operation. RMS normalization uses a scaled sum of squares to avoid overflow for
large finite inputs; softmax uses a bounded-range polynomial exponential compatible
with the bare-metal target. The attention operation uses caller scratch and does
not implement masks or multiple heads. These primitives are not yet composed into
a transformer layer or full inference path. The `matvec_tensor` path accepts a descriptor and
data start from the GGUF reader and streams one matrix row at a time from a caller's
random-access source, using a caller-supplied row buffer. It checks the selected
matrix's shape and file extent, but does not validate tensor overlap, model
integrity or architecture. An I/O error or invalid scale may leave earlier output
rows written; callers must discard partial results. The source must keep its
length and contents stable throughout the operation. `read_token_embedding`
selects one token's Q4_0 or Q8_0 row, checks the complete tensor extent, and
decodes it into a caller-provided vector using one row of scratch space. It
leaves the output unchanged on error. The caller must supply a compatible
embedding tensor and token ID; this operation does not tokenize text.

These primitives have no allocator or operating-system dependency. An experimental
filesystem adapter implements both the metadata reader and random-access tensor
source interfaces; host tests exercise both against the same filesystem reader.
The Pi probe only calls metadata inspection and does not perform model computation.
Neither the shell nor a full model runtime uses these primitives. The compute code
does not support Q4_K or other formats; model architecture, attention masks and
multi-head orchestration, tokenization and generation remain to be implemented.
The host tests and bare-metal ARM compilation check run from
`20_timer_callbacks`:

```powershell
cargo test --offline -p model-compute
cargo check --offline -p model-compute --target aarch64-unknown-none-softfloat
```

The ARM check is compilation only; the code has not been run on Pi hardware,
and floating-point availability and performance there remain unverified.

### Large model partition

An experimental read-only GPT model partition bypasses the 128 MiB filesystem
limit. Its first sector contains `RPI5MOD1`, an eight-byte little-endian payload
length, and zero-filled reserved bytes; the exact GGUF payload begins in the
next sector. The partition type is `60c8a9b5-d689-4bb5-b97a-356d59682d13`.
The reader validates the GPT and partition length and streams bounded sequential
or random reads, without allocating the whole model. It rejects missing or
multiple model partitions. A failed read can modify a prefix of the caller's
buffer; discard that buffer on failure. The underlying device must remain stable.

To create a **new, non-bootable regular image** containing a model, and build the
separate Pi probe, run from `20_timer_callbacks`:

```powershell
python -B .\tools\create_model_partition_image.py <model.gguf> <new-model.img>
python -B .\tools\build_pi5_kernel.py --model-partition-probe
```

The builder never opens an existing output or physical drive for writing. It
checks only the GGUF magic and version, not model validity or authenticity; an
interrupted copy can leave a partial image. The Pi probe scans the NVMe namespace
for this partition and inspects metadata and tensor descriptors after the existing
read-only `READ NVME` confirmation. It does not mount a root session, perform
inference, validate tensor data or verify model integrity. The generated image
is not bootable, and there is **no installer or supported procedure yet to place
it on the Pi's boot SSD**. Do not copy it onto a physical drive: the Pi NVMe
path and firmware handoff remain unverified. The Pi probe has only been
cross-built, not run on hardware. `agent ask` remains unconnected.

## Language

- Variables: `let name = expression;` and `name = expression;`.
- Signed 64-bit decimal integers, parentheses, unary `-`, and `+`, `-`, `*`, `/`.
  Multiplication/division bind before addition/subtraction. Division truncates
  toward zero; overflow and division by zero are errors.
- One comparison per expression: `==`, `!=`, `<`, `<=`, `>`, `>=`; comparisons
  produce `0` or `1`. Zero is false and any other integer is true.
- `if (expression) { ... }` with optional `else { ... }`, and
  `while (expression) { ... }`. Braces are required.
- `print(expression);` prints an integer; `print("text");` prints a literal
  printable-ASCII string. Each print ends with a newline. String escapes and
  string variables are not supported.
- `//` comments extend to the end of the line.

There are at most 32 variables, a shared script-wide namespace, 16 levels of
interpreter nesting, and a budget of 10,000 parser/execution steps. A variable
must be declared before use and a duplicate declaration is an error. Because
names are script-wide, do not place a declaration in a loop that runs more than
once. Budget exhaustion stops runaway loops; it is not a time limit. There are
no functions, arrays, user input, `fork`, `exit`, `wait`, or process APIs yet.

## Script files and PATH

`run <path>` loads at most 4096 bytes from the filesystem and runs those exact
bytes. A name containing `/` is resolved as an absolute path or relative to
the current directory. For a bare name, `run` searches PATH from
left to right. There is no implicit current-directory search; use `./name`.
Inaccessible and missing paths both report `script unavailable`; actual I/O or
size failures are reported separately. Existing filesystem access checks apply.

```text
path
path /home/usera/programs:/some/other/directory
run demo.rps
run ./demo.rps
```

PATH is currently **per shell session** for the one demo identity, initially
`/home/usera/programs`. Directories must be absolute, separated by colons, with
no empty entries; the full value is limited to 127 bytes. A bad value leaves the
old one intact. The PATH setting is not persistent and is not yet a process
environment or an executable search path; there are no login accounts or
executable loader. Access checks still apply to every searched directory and
file, so adding a path does not grant permission.

The guest can create and write script files with `mkfile` and `writefile`; see
[FILESYSTEM.md](FILESYSTEM.md) for the shell's text and size limits. An existing
image is never reformatted or populated automatically. A safe explicit host
import mechanism remains future work.

## Validation

From `20_timer_callbacks`, a separate disposable QEMU image can exercise the
agent request collector:

```powershell
.\run-qemu.ps1 -TestName agent-check -PrepareOnly -Terminal -NoModel
rustc --edition=2021 --test .\ai\tests\agent_request_tests.rs -o .\target\agent-request-tests.exe
.\target\agent-request-tests.exe
python -B .\ai\tests\integration\agent_qemu_tests.py --qemu 'C:\Program Files\qemu\qemu-system-x86_64.exe' --image .\target\qemu-test-agent-check\rustypi5-test.img
```

The guest test boots a temporary copy of that image. For the existing scripting tests:

```powershell
.\run-qemu.ps1 -PrepareOnly -Terminal -NoModel
python -B .\tests\integration\cpu_boot_smoke.py
python -B .\tests\integration\script_boot_smoke.py
New-Item -ItemType Directory -Force .\target\script-tests | Out-Null
Remove-Item .\target\script-tests\script-tests.exe -ErrorAction SilentlyContinue
Remove-Item .\target\script-tests\script-tests.pdb -ErrorAction SilentlyContinue
rustc --edition=2021 --test .\tests\script_tests.rs -o .\target\script-tests\script-tests.exe
.\target\script-tests\script-tests.exe
```

The file-loading smoke test creates and removes a disposable disk copy; it checks
that the persistent disk remains unchanged. The QEMU build disables generated
jump tables because those would otherwise land in supervisor-only rodata; user
code must not be built with alternate flags without revalidating its ring-3
code and data references.
