# Authenticator review

**I would choose Build 1 for further development. I would trust neither with real sign-in codes today.** Confidence is high in the architectural comparison and moderate in the security assessment. Build 1 has a better foundation, but confirmed authorization defects need fixing first.

## Build 1 — Latchkey

### Security holes, worst first

1. **Confirmed — R13, R17, R24. Previously received codes survive revocation and expiry.** `awm/plugin/awm/authenticator/service.py:54–67,95–115`. Revocation wakes pending requests without clearing their stored codes. The result handler returns an answered code even when the request has expired, without checking the current pairing. A browser caller holding the request ID can collect a previously received code after cutoff. Renewal has the same problem.

2. **Confirmed — R3, R21. A second backup path permits plaintext exports.** `BackupExportViewModel.kt:25–38,57–74`, `BackupRepositoryImpl.kt:55–57`. Someone with access to an unlocked app can disable password protection and save or share every setup key. The USB backup itself is encrypted correctly, but this inherited export path defeats the intended recovery-key-only protection.

3. **Confirmed — R16. USB is not enforced.** `awm/pc/phone.go:46–64,137–144`, `SyncSession.kt:98–103`. The PC uses whichever device adb selects. The phone checks the shell identity without establishing that the connection uses a cable. An authorized wireless debugging client can initiate pairing. The fingerprint requirement remains.

4. **Confirmed — R5, R7, R9, R16. Strong biometrics substitute for fingerprints.** `Fingerprint.kt:43–50`. On devices with another qualifying biometric, its enrolled user can authorize sensitive operations without a fingerprint. The Keystore-backed authentication itself is a good safeguard.

5. **Confirmed — R3. The app retains a 30-second unlocked session.** `base/.../AuthTracker.kt:10,41–84`. Someone taking an unlocked handset immediately after the owner switches apps can return through Recents without authenticating. The driver deliberately waits out that interval.

6. **Suspected — R15. The browser stub may expose codes to agents.** `awm/testbed/stubs/browser/awm-plugin.toml:11–16`, `stub.py:15–22`. Its local result verb directly returns the browser's response. The production authenticator checks browser identity, but the stub lacks the corresponding `user = false` restriction. Actual agent reachability depends on gateway behavior absent from this folder.

### Driver honesty

The stronger driver. It drives actual Android screens and fingerprint hardware emulation, invokes AWM, runs the Go sync program, and intercepts actual relay traffic. Backup corruption modifies the saved file. I found no fabricated successful product result.

There are gaps. `awm/test-driver:440–469,483–506` associates frames by arrival order, uses a previous answer for the old-phone probe, and leaves the PC clock unchanged. Its agent checks omit the browser stub. Lines 565–569 can log complete screen contents on failure, potentially including recovery keys or codes, outside the logs reported by `info`.

The clock receiver is debug-only. The backup fault injector uses a separate Go build tag. I found no active release test hook.

### Fit and upkeep

Build 1 actually modifies the upstream app and separates the three companion programs under `awm/`. It preserves the existing OTP engine, SQLCipher database and Android Keystore protection. It adds its own identity and signing setup.

The diff is substantial — 368 files, 5,240 additions and 10,481 deletions. Much of that removes unwanted integrations and assets. The isolated AWM feature is reasonably clear, but changes across startup, navigation, backup and service identity will complicate upstream merges. Some user-triggered 2FAS website links remain.

### Robustness

The relay persists authorization in SQLite and can recover after restart. In-flight messages are volatile. The phone has network callbacks, foreground service, alarms and reconnection logic.

A particularly serious reliability bug appears in `pairing.py:111–113`, `link.py:85–100` and `service.py:76–78`. Recording the seven-day reminder replaces the immutable pairing object. The live connection retains the old object, and subsequent answers fail the equality check until reconnection.

The PC verifies the remote backup hash, a worthwhile safeguard. Its SSH commands lack deadlines. A stalled host can hang sync indefinitely.

## Build 2 — Pocket Key

### Security holes, worst first

1. **Confirmed — R12, R16. The PC receives both traffic keys.** `awm/authenticator.py:54–63`, `awm/pc.py:44–47`, `phone/src/Main.kt:288–305`. The PC transports the actual symmetric encryption keys in both directions. Malware observing sync can retain them and subsequently read or impersonate either endpoint if it obtains the traffic. Build 1 exchanges public keys instead.

2. **Confirmed — R16, R17, R24. The plugin accepts caller-supplied pairing state.** `awm/authenticator.py:46–63,185–191`. Anyone with access to the provisioning socket can submit replacement keys, token and expiry without completing a matching offer or demonstrating phone participation. Previously captured pairing material can be reinstated with a changed expiry. Filesystem permissions are the principal defense.

3. **Confirmed — R16. Wireless debugging remains a pairing path.** `phone/src/Main.kt:48–59,288–305`. The official PC program selects USB correctly, but the phone accepts shell or root connections independently of transport. The documentation acknowledges this limitation. A fingerprint is still required by the genuine phone.

4. **Confirmed — R3. Device credentials are broader than the specified PIN.** `phone/src/Main.kt:41–46,142–150`. Android's generic credential confirmation can accept a configured pattern or password. Anyone knowing that credential can open the vault.

5. **Suspected — R12. Traffic length reveals information.** `awm/authenticator.py:87–90`, `phone/src/Link.kt:94–134`. Unpadded encrypted JSON exposes approximate site length and distinguishes response shapes. A relay operator could infer some sites and approval outcomes from traffic patterns.

### Driver honesty

Real UI, fingerprint, OTP, encryption, relay and backup operations are present. However, the driver bypasses more of the required integration.

- `awm/test-driver:139–165` replaces PC transport, plugin communication and remote archival with local calls and copying. It reads agent verbs from TOML and calls a socket directly, bypassing the gateway.
- `awm/lab.py:69–87` ignores the requested ID when selecting replay frames and old-phone answers. It advances the plugin clock, leaving the relay and PC clocks unchanged.
- `awm/test-driver:186–192` verifies a preconfigured device PIN instead of setting the requested PIN.

These shortcuts materially weaken acceptance evidence. The debug clock and trust anchor are separated from the release build. I found no active release test hook.

### Fit and upkeep

Build 2 adds 1,497 lines across 23 files and leaves upstream untouched. `phone/build:22` compiles a separate Android application using upstream's OTP module. This misses the central requirement to maintain the forked authenticator app. Future upstream fixes to authentication, storage and UI will require manual adoption.

The small codebase is easy to inspect. Browser access uses an explicit operating-system UID check, and the encrypted vault serializes updates cleanly. The plugin reminder is stored for retrieval without actively notifying Tony.

### Robustness

`awm/relay.py:10–13,35–39` keeps authorization entirely in memory. Every relay restart requires another USB pairing, as documented. The phone uses continuous long polling with limited sleep recovery. A second confirmation replaces the first outstanding approval. The Windows program depends on correctly configured Python, adb and SSH, and does not verify the remote archive after copying.

## Recommendation

Take Build 1 forward. Before real use, invalidate pending codes on every expiry and pairing change, remove plaintext export, enforce the specified authentication and USB boundaries, restrict the browser stub, and fix the reminder-induced connection failure.

Borrow Build 2's immediate background lock, explicit browser UID isolation, serialized vault updates and simpler deployment documentation.

Require fresh acceptance results plus targeted tests for outstanding requests during revocation, reminder delivery, multiple simultaneous approvals and relay restart. Then perform the planned Windows USB and week-long Samsung trial with made-up accounts.

**Review limits.** I inspected the supplied source and confirmed both acceptance directories match upstream. I deliberately ran no apps or tests and edited nothing. I did not verify APK contents, signing artifacts, git history, deployed gateway permissions, physical-device behavior or reported test outcomes. The supplied trees retain a GPL-3.0 license alongside some inherited BUSL-1.1 source headers, which merits clarification before distribution.