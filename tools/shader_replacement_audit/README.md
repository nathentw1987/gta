# Shader replacement audit

Compare two extracted LARP shader-replacement directories and optionally their play logs. The tool is read-only and uses only the Python standard library.

Example PowerShell invocation:

    py -3 tools/shader_replacement_audit/shader_replacement_audit.py OLD\bin\shader-replace NEW\bin\shader-replace --old-log OLD\bin\play.log --new-log NEW\bin\play.log

Example Linux invocation:

    python3 tools/shader_replacement_audit/shader_replacement_audit.py "$OLD/bin/shader-replace" "$NEW/bin/shader-replace" --old-log "$OLD/bin/play.log" --new-log "$NEW/bin/play.log"

The report lists added, removed, and content-changed files with SHA-256 hashes and byte sizes, pairs .interface sidecars with matching .dxil files, and compares the latest shader-replacement and static-sampler log summaries. Add --json for machine-readable output.

A missing sidecar is reported as an observation, not an error: not every replacement requires one. This audits prebuilt release packages; it does not run shader translation or replace the translator A/B tooling.

Run tests with:

    python3 -m unittest discover -s tools/shader_replacement_audit -t tools -p 'test_*.py' -v