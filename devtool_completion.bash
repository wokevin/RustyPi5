#!/usr/bin/env bash

# Complete the repository devtool's supported command names.
complete -W "clean clippy copyright diff fmt fmt_check make make_xtra misspell ready_for_publish ready_for_publish_no_rust test test_boot test_integration test_unit update" devtool
