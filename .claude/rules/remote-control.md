---
paths:
  - "Gannin/Remote/**"
  - "GanninPhone/**"
  - "Packages/GanninRemote/**"
---
# Remote control (iPhone)

An iPhone app that answers Claude Code sessions on this Mac over the local network (plans/2026-10-13-ios-remote-control.md, requirements/ios-remote-control.md, docs/ios-remote-control-testing.md). `Packages/GanninRemote` is the wire protocol both sides share; `Gannin/Remote/` is the Mac host; `GanninPhone/` is the app.

## Trust
- Never listen without TLS and a pinned key: a paired phone can approve commands that run as the user. `RemoteTransportSecurity` (Mac) and `ClientTransportSecurity` and `PairingHandshake` (phone) are the seams; `UnconfiguredTransportSecurity` makes `RemoteHost` refuse to start. Don't add a listener that works without them.
- Build every connection's TLS from `PinnedTLS.parameters`. Never run system trust evaluation in its place: the certificates are self-signed, so it would fail, and loosening it to pass would trust any certificate. The verify block decides on the key's fingerprint alone, and TLS 1.3 is the minimum because its CertificateVerify is what proves the peer holds that key.
- Read the peer's key for a connection with `PinnedTLS.peerFingerprint(of:)`, from that connection's TLS metadata. Never keep it from the verify block in a shared variable: the block isn't told which connection it runs for.
- An unpaired key reaches `PairingConnection` and nothing else, and only while a pairing code is on offer. Never route it into `RemoteConnection`, and never let a message state a fingerprint: each side's proof covers the fingerprint it saw in TLS, which is what defeats a relay.
- The Mac's "Pair <phone>?" confirmation has Don't Pair as its default. `PairingConnection` saves the phone before telling it pairing succeeded, so a phone that believes it is paired always is.
- Never look up this device's identity with a `kSecClassIdentity` query by label: macOS ignores the label and returns the first identity in the keychain. `DeviceIdentity` builds it from the certificate, and the certificate's common name is the label, because macOS files certificates under their common name and ignores `kSecAttrLabel`. Keychain writes in `DeviceIdentity` take a lock: the file-based keychain fails when keys are made concurrently.
- Never store a device's public key in the keychain, only the private key (`kSecPrivateKeyAttrs`): on iOS an identity query can pair the certificate with the stored public key, and the TLS handshake then fails to sign (`SecKeyCreateSignature` -50).
- Changing a device's key unpairs every device paired to it. Never regenerate it to fix a connection problem.
- Pair with the 128-bit `PairingSecret` (QR or the 26-character code), never a short code: a device relaying the exchange can guess a short code's proof offline and pair itself. `PairingWindow` spends it on one attempt in two minutes. It is spent when the phone's proof is checked, never by a request alone: spending it on connect would let any device on the network use the code up without guessing it.
- Check the phone is still in `PairedPhones` on every message, not only when it connects: revoking must take effect on a connection already open.
- Never log or store the pairing secret, or the text of prompts and commands.

## Intents
- The phone sends intents (`RemoteIntent`), never terminal keys: the store owns how a choice reaches claude, so a change in claude's prompt rendering is fixed in one place.
- `RemoteIntentHandler` is the only way an intent reaches `SessionStore`, through `RemoteSessionControl`, using the methods the notification quick replies use (`answer`, `approvePermission`, `interrupt`, `submit`, `switchMode`). Add no new way of driving a terminal for the phone. Starting a review and starting work or a plan on an issue (below) are the only paths around it: they start a session rather than answering one, and launch it with `SessionStore.open`, as an automatic review is launched.
- A decision must name the prompt it answers (`RemotePrompt.id`, the question's or the tool's id). Refuse `promptGone` when it differs: otherwise a tap that arrives after the Mac answered lands on the next prompt.
- A choice must be one `permissionChoices` shows on the terminal's screen. Never offer or send a bare Allow when the choices haven't drawn.
- Refuse a mode switch under a pending prompt, as the Mac does: the keys would go to the prompt.
- Post a review from the phone only with the `revision` of a preview the phone showed, and read the PR afresh before comparing (`remotePostReview`): the revision covers the inline comments, body, head commit and threads, so a push, or a comment that already says one of the findings, refuses `reviewChanged` instead of posting what the person didn't see. Make it a SHA-256 of a fixed encoding (`ReviewPostPlan.revision`), never `Hasher`: it's seeded per launch.
- Offer and refuse a finish only through `SessionStore.remoteFinish(_:)`, so the phone never finishes a session the Mac wouldn't: Finish and Clean Up removes worktrees with unpushed work. Classify reviews and plans before it, as a plan's `planning.json` is read from its worktree.
- Start a review from the phone only through `RemoteRequestedReviews.start`, for a PR still in `EngineerWatch.waitingReviews`, in the harness `SessionStore.requestedReviewHarness` picks (the menu bar's Review with Claude uses it too), and never as `automatic`: automatic runs post by themselves and count against the review cap. Never take a repo or PR from the phone beyond its ID, or a paired phone could start Claude on any PR.
- Start Work on This or Plan This from the phone only through `RemoteOwnIssues.start`, for an issue in the list it would send now (`Inbox.yourIssues`), named by ID alone: never take a repo, issue number or harness from the phone, or a paired phone could start Claude on anything. Work on This makes its session through `WorkOnThisLauncher.makeSession`, as the Mac's button does, so the two can't drift, and records it in the harness only when the phone said Commit to Harness or the Mac records without asking (`recordsWithoutAsking`): recording commits to GitHub, which the person confirms first.
- Review Again from the phone goes through `SessionStore.reviewAgainByHand`, as the Mac's button does, and is offered only while `canReviewAgain` holds: typed while claude works or a prompt waits, the request lands in that prompt, and after claude exits it goes to bash. Never through `reviewAgain` (Look Again's), which makes the round automatic, so it could post by itself.
- List your pull requests for the phone only through `Inbox.yourPullRequests` and `Inbox.standing`, from a `Workload` built with a window's options (`RemoteOwnPullRequests`): a list or wording of its own would drift from the Inbox's, and skipping `Workload` shows PRs the Inbox hides (hidden items, excluded repos and people, drafts under Exclude drafts).
- Enforce Post Review's rules on the Mac, not only in the phone's UI: Comment only on the viewer's own PR, nothing posted while a workflow run is unfinished (`reviewIsFinal`), and nothing empty unless it approves.
- Send a preview only through `RemoteReviewPreview.fitted()`: `RemoteConnection.send` closes the connection on a message over 256 KB. The phone doesn't post a preview cut short (`isComplete`), as the person hasn't seen all of it.

## Wire
- Changing a message's shape changes what an older phone or Mac can read: bump `RemoteProtocol.version`. The version is checked before the message, so the other side says "update" rather than misparsing.
- Never leave a session out of the snapshot while it needs you (`RemoteSessionMirror.isListed` hides reviewer helpers otherwise, a work session's and a PR review's specialists alike): its prompt could then be answered only on the Mac. The exception is a finished review or ended plan and its helpers (`archivedAt` on the session or its tab's owner): finishing ends them, so there's nothing left to answer.
- A snapshot must fit one frame (256 KB): `RemoteSessionMirror` caps sessions and text. Raise a limit only after checking the frame still fits.
- Keep the package free of app and UIKit/AppKit dependencies: it is built for macOS and iOS and tested with `swift test --package-path Packages/GanninRemote`.

## Phone app
- There is no push: iOS suspends the app soon after it leaves the screen, so "Needs you" shows only while it's open. Don't claim background alerts.
- End `RemoteClient`'s background task in its expiry handler, and every path that leaves the background: iOS kills an app whose background task is still open when its time runs out.
- Built in Swift 6 with main-actor default isolation, as the Mac app. Models and the security seams are `nonisolated` so they cross into `Network` callbacks.
- Keep the open Mac, the open session (or Needs you, Your pull requests or Your issues, `OpenPlace.list`, which take its place) and the `RemoteClient` in `OpenPlace`, which the app holds above the lock and both of `MacsView`'s layouts (three columns when the horizontal size class is regular, a stack otherwise), and push a Mac or session only by `PhoneRoute` value: folding, unfolding or turning the phone swaps the layout, and the lock replaces `MacsView` altogether, so state kept inside either, or a push by destination, is lost.
- A pushed screen reads the client from `OpenPlace` in its own body (`RouteScreen`), never from a value its `navigationDestination` closure captured: after unlocking, the Mac's screen was pushed before the connection existed, and it stayed black until Back.
- Never commit Berkeley Mono's font files, or name them in `project.yml` or `Info.plist`: it's licensed, and `GanninPhone/Fonts/` is git-ignored so only local builds carry it. Set code, commands and paths with `Font.code`, which registers whatever font files the bundle has at runtime and falls back to the system monospaced design, so a build without them (CI's) still works.
- The app asks for Face ID or the passcode at launch and after a minute away (`AppLockPolicy`), and stays locked on a phone with no passcode.
