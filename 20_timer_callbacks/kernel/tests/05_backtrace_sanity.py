# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) 2022-2023 Andre Richter <andre.o.richter@gmail.com>

SUBTESTS = [
    ('Panic produces backtrace', None, 'Kernel panic!'),
    ('Backtrace header', None, 'Backtrace:'),
    ('Panic frame', None, '| core::panicking::panic'),
    ('Nested frame', None, '| _05_backtrace_sanity::nested'),
    ('Kernel entry frame', None, '| kernel_init'),
]
