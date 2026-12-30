#!/bin/sh
# All the programs, ready to install, in target/release-fast.
cd "$(dirname "$0")" && cargo build --profile release-fast -p setari -p poze -p notite -p filme -p pdfuri -p capturi -p ceas -p reportofon -p forja -p vizor -p zile -p biletele -p birou
