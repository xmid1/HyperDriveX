# Cross-Platform Tests

Status: PLANNED for end-to-end/product tests. Codec and mock-transport session
tests live in `protocol/hdp/tests/`; block-store tests live in
`android/storage-engine/tests/`; fuzz targets live in `protocol/hdp/fuzz/`; JVM
vector conformance lives in `protocol/jvm-conformance/`.

Planned suites:

- `integration/`: Windows service ↔ Android server session and data tests.
- `fuzz/`: future end-to-end fuzzing for journal records and pairing inputs;
  current HDP frame/stream/payload targets live in `protocol/hdp/fuzz/`.
- `fault_injection/`: disconnect, crash, power-cut, duplicate write, corrupted
  frame, and reconnect tests.
- `benchmarks/`: diskspd/fio/iperf/JSON result capture with configuration and raw
  artifacts.

No test in this directory has been implemented or run.
