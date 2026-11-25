# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) 2019-2023 Andre Richter <andre.o.richter@gmail.com>

SUBTESTS = [
    ('Transmit and Receive handshake', b'ABC', 'OK1234'),
    ('Transmit statistics', None, '6'),
    ('Receive statistics', None, '3'),
]
