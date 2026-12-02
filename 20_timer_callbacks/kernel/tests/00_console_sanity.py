# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) 2019-2023 Andre Richter <andre.o.richter@gmail.com>

SUBTESTS = [
    ('Console ready', None, 'READY'),
    ('Transmit and Receive handshake', b'ABC', 'OK1234'),
    ('Transmit statistics', None, '11'),
    ('Receive statistics', None, '3'),
]
