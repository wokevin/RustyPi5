# Local model files

Model weights are downloaded separately and kept in this directory, not in Git.
Keep this catalog, tokenizer sidecars and source code in Git. Prepared model disk
images belong under `20_timer_callbacks/target`, which is also ignored.

## TinyLlama 1.1B Chat v1.0 (current experimental model)

- Original model: [TinyLlama/TinyLlama-1.1B-Chat-v1.0](https://huggingface.co/TinyLlama/TinyLlama-1.1B-Chat-v1.0).
- GGUF publisher: [TheBloke/TinyLlama-1.1B-Chat-v1.0-GGUF](https://huggingface.co/TheBloke/TinyLlama-1.1B-Chat-v1.0-GGUF).
- Pinned publisher revision: `52e7645ba7c309695bec7ac98f4f005b139cf465`.
- Filename: `tinyllama-1.1b-chat-v1.0.Q4_0.gguf`.
- Format: little-endian GGUF v3, Q4_0 (with a Q6_K output matrix).
- Size: **637,699,456 bytes**.
- SHA-256: `da3087fb14aede55fde6eb81a0e55e886810e43509ec82ecdc7aa5d62a03b556`.
- [Pinned download](https://huggingface.co/TheBloke/TinyLlama-1.1B-Chat-v1.0-GGUF/resolve/52e7645ba7c309695bec7ac98f4f005b139cf465/tinyllama-1.1b-chat-v1.0.Q4_0.gguf).
- License: Apache-2.0, as declared in the [pinned model card](https://huggingface.co/TheBloke/TinyLlama-1.1B-Chat-v1.0-GGUF/blob/52e7645ba7c309695bec7ac98f4f005b139cf465/README.md). Review the upstream terms before redistribution.

This is an experimental inference candidate, not an endorsement of its code
quality or a final model selection. It can invent APIs and ignore bare-metal
constraints. Raspberry Pi hardware inference has not been verified. The current
runtime and tokenizer are model-specific; other GGUFs are not automatically
compatible. See [Assistant behavior and limitations](../../SCRIPTING.md).

### Download and verify

Run from the repository root in PowerShell. Download to a new temporary filename
so an existing local model is not overwritten:

```powershell
$model = Join-Path (Get-Location) '20_timer_callbacks\ai\models\tinyllama-1.1b-chat-v1.0.Q4_0.gguf'
$download = "$model.download"
if ((Test-Path -LiteralPath $model) -or (Test-Path -LiteralPath $download)) { throw 'Model or download already exists; verify it rather than overwriting it.' }
curl.exe --fail --location --output $download 'https://huggingface.co/TheBloke/TinyLlama-1.1B-Chat-v1.0-GGUF/resolve/52e7645ba7c309695bec7ac98f4f005b139cf465/tinyllama-1.1b-chat-v1.0.Q4_0.gguf'
if ($LASTEXITCODE -ne 0) { throw "Download failed; inspect the partial file at $download" }
if ((Get-Item -LiteralPath $download).Length -ne 637699456 -or (Get-FileHash -LiteralPath $download -Algorithm SHA256).Hash -ine 'da3087fb14aede55fde6eb81a0e55e886810e43509ec82ecdc7aa5d62a03b556') { throw "Model verification failed: $download" }
Move-Item -LiteralPath $download -Destination $model
```

For an existing model, verify its size and SHA-256 against the values above before
using it. Never load an incomplete download.

### Matching tokenizer sidecar

The tracked `tinyllama-1.1b-chat-v1.0.merges.bin` contains the vocabulary and BPE
merge ranks required by this runtime:

- Size: **1,073,923 bytes**.
- SHA-256: `f6c1a23d331065fb3a9814d18fda826e616a552881f08fe185af2579b4464565`.
- Generator: [`tinyllama_merges.py`](../tools/tinyllama_merges.py), using the matching upstream TinyLlama `tokenizer.json`.

The loader verifies that the sidecar vocabulary matches the GGUF. Do not reuse it
with unrelated models.

### Launch

From `20_timer_callbacks`, use `run-qemu.ps1 -ModelImage
.\ai\models\tinyllama-1.1b-chat-v1.0.Q4_0.gguf`. The launcher creates a separate
model disk under `target`; the source GGUF remains read-only. A graphical launch
without an explicit model option opens a picker. Use `-NoModel` to omit inference.

## Adding future models

For each supported candidate, record its name, exact filename, publisher,
immutable download revision, byte size, SHA-256, license, tokenizer requirements
and verified runtime targets here. Keep large weights out of Git, including
history. Model-dependent CI jobs must acquire and verify the required weights;
ordinary source builds should not require uploading weights to GitHub.
