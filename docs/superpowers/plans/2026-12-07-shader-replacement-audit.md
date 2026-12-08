# Plan: shader replacement package audit

1. Add synthetic unittest cases first for file inventory comparison, SHA-256 changes, sidecar pairing, latest log-summary extraction, and JSON CLI output.
2. Implement the read-only scanner and deterministic report using only the Python standard library.
3. Add a short usage README with Windows and Linux examples; state that this compares release packages, not translator output.
4. Run the new unit tests, existing Python tooling tests, py_compile, and a smoke comparison against two temporary synthetic package trees.
5. Review the final diff for input immutability, Python 3.9 compatibility, and accidental generated files before opening a focused PR linked to #2868.