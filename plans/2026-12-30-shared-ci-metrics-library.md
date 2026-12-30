---
type: plan
status: In progress
summary: Move the CI metric calculations the Mac app and the GPUI pilot both make into a Rust library, ci-metrics/, which the pilot depends on and the Mac app calls through UniFFI.
issues: [andrew-waters/gannin#707]
domains: [metrics]
touches: [andrew-waters/gannin]
owner: dwrss
---

# Shared CI metrics library

## Context

The Mac app (`ActionsMetrics.swift`) and the GPUI pilot (`metrics.rs`) each calculated CI metrics,
so a change to one could leave the two showing different numbers for the same runs.

## Decisions

- **A library, not a service:** the calculations are over data each app has already cached.
- **`ci-metrics/` with its own lockfile, no root workspace:** the pilot's patches, `target/` paths
  and bundle scripts stay as they are.
- **UniFFI behind a cargo feature:** the Swift bindings are generated, and the pilot doesn't build them.
- **A static library:** nothing extra to embed or sign.
- **The generated Swift has its own `nonisolated` target:** the app's `MainActor` default would
  otherwise apply to it ([uniffi-rs #2818](https://github.com/mozilla/uniffi-rs/issues/2818)).
- **Days and weeks are cut with the system's zone data** (`chrono::Local`) in both apps, so they
  agree with each other and with the dates Foundation labels them with.
- **The Mac app works CI numbers out off the main actor,** in the drill-in pages, charts, the
  Overview's red workflows and the weekly digest too. Scorecards still don't.
- **Each app keeps its window, repo filtering, fetching and caching.**
- **Days skipped by a clock change are counted:** after a skipped midnight (Chile, Cuba) the old
  Swift day buckets were empty.
- **The pilot counts calendar days, as the Mac app does,** not 24-hour days.

## Tasks

- [x] Library with tests
- [x] Swift bindings and Xcode build
- [x] Compare old Swift with the library on a shared fixture
- [x] Switch both apps and delete their copies
- [x] CI and release
- [x] Contributor docs and CHANGELOG
