# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) 2022-2023 Andre Richter <andre.o.richter@gmail.com>

import re

SUBTESTS = [('Detect invalid frame pointer', None,
             re.compile(r'Encountered invalid frame pointer \(.*\) during backtrace'))]
