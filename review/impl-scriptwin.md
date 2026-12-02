# impl-scriptwin
- Python: every subprocess.run/Popen/check_* in scripts/ and tests/ now passes creationflags (CREATE_NO_WINDOW), via AST edit.
- tests/relay-sim/build.ps1: Invoke-HiddenCmd (CreateNoWindow) replaces `cmd /c`; VSCMD_SKIP_SENDTELEMETRY=1 stops vcvars' `powershell iex`.
- scripts/ops/gc-targets.ps1: rd via Invoke-Bounded (-NoNewWindow).
- scripts/check_no_console.py: scripts section + self-test.
