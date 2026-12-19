# HDP Specification

The normative HDP v1 specification is maintained at:

- [../../docs/HDP_SPECIFICATION.md](../../docs/HDP_SPECIFICATION.md)

Reference implementation:

- [../hdp](../hdp)

Shared golden frames:

- [../test_vectors/hdp_v1_vectors.json](../test_vectors/hdp_v1_vectors.json)

Machine-readable registry:

- [../schemas/hdp_v1_messages.json](../schemas/hdp_v1_messages.json)

Current status (2026-12-18): wire format, payload codecs, and sans-I/O
client/server session engines implemented and tested; proposed AUTH profile
(method 1 pairing-key HMAC and method 2 TLS-exporter HMAC), bounded PARTIAL
reassembly, pinned TLS 1.3 transport binding (Android listener, Windows
connection/service), and Kotlin/JVM vector conformance are implemented and
tested (loopback/host; AUTH awaits independent review). Discovery, adaptive
multi-bearer failover, and recovery execution are planned.
