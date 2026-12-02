# SPDX-License-Identifier: MIT OR Apache-2.0

# KNOWN FAILURE (2026-12-02): QEMU Pi 3 boot panics because the DWC2 USB core
# soft reset does not complete, before reaching this output. Cause unconfirmed.
EXPECTED_PRINT = 'Once 5'
