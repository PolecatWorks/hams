# Product Requirements Documents (PRDs)

This directory contains the foundational Product Requirements Documents that describe the domain concepts, capabilities, user journeys, and behavioral invariants of **HaMS (Health and Monitoring System)**.

> **Authoring Standard**: All new or refreshed PRDs must follow [`PRD_TEMPLATE.md`](./PRD_TEMPLATE.md) and the document taxonomy in [`AGENTS.md`](../../AGENTS.md).

## Product PRDs
* [HaMS Core: Kubernetes Application Lifecycle, Health Probes & Telemetry](./hams-prd.md)
* [Cross-Language C-API & Unified Host Logging Aggregation](./c-api-and-logging-prd.md)
* [Safe Rust Consumer Wrapper (`hamsrs`)](./hamsrs-prd.md)
* [Multi-Language Reference Samples & Integration Quickstarts](./samples-prd.md)

## Architecture, Platform & Related Indexes
* [Architecture, Contracts & Platform Standards](../architecture/README.md)
  * [C-ABI, FFI Ownership, Logging & HTTP Endpoint Contract](../architecture/c-abi-and-ffi-contract.md)
  * [Build System, CI/CD, Multi-Arch Container & Helm Packaging](../architecture/ci-cd-and-packaging.md)
* [Specifications (Specs)](../specs/README.md) — Derived TDD implementation contracts.
* [Research Notes](../research/README.md) — Exploratory technical evaluations and trade-off analyses.
