---
type: plan
status: in-progress
summary: "Copy each response into contiguous storage in RESTCache.store so the memory it holds matches the bytes counted against its 20 MB limit, instead of keeping URLSession's 20 KB network buffers alive."
issues: [andrew-waters/gannin#648]
touches: [andrew-waters/gannin]
owner: dwrss
---

# RESTCache retains more memory than its limit

`RESTCache.store` keeps the `Data` as `URLSession` returned it. The issue's heap census shows the cache retaining more than the `data.count` it charges to `byteLimit`; the likely cause (not yet confirmed) is that this `Data` is backed by `dispatch_data` made of 20 KB read buffers, which stay allocated while referenced.

## Tasks

- [x] `RESTCache.store` copies the body with `data.withUnsafeBytes { Data($0) }` and counts the copy. `Data(data)` would share the buffers.
- [x] Keep the 20 MB limit, eviction order and quarter-of-the-limit rule unchanged.
- [x] Test: a `Data` with a custom deallocator, stored and then released by the caller, is deallocated while the entry still returns equal bytes.
- [x] `RESTCacheTests` (ETag replay, eviction, quarter rule, 304 at cost 0) still pass.
- [x] CHANGELOG line under Fixed. No docs-site change.
- [ ] Manual check on a Release build: `heap -addresses dispatch_data_t` after the same uptime shows no more than about 1,000 live 20 KB blocks, and the count stops growing once the cache is full.
