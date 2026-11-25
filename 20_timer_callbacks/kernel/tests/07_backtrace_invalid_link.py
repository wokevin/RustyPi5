# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) 2022-2023 Andre Richter <andre.o.richter@gmail.com>

import re

SUBTESTS = [('Detect invalid link', None,
             re.compile(r'Link address \(.*\) is not contained in kernel .text section'))]
