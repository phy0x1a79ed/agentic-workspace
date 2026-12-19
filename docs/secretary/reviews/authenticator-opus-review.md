# Blind review: build 1 and build 2

I read the code and ran nothing. Neither folder contains test results, so I can't say which acceptance tests pass.

**Verdict:** trust build 1, after fixes. Build 2 is neat, but it is a new app rather than the fork you asked for, and it loses its pairing whenever the relay restarts.

## Build 1 (Latchkey)

### 1. Security holes
I found no way to get a code or setup key past the levels.

1. **Any process under the plugin's OS account can act as the plugin (R15, medium).**
   - Keys and the relay token sit in `pairing.json` (`plugin/awm/authenticator/pairing.py:72-79`), readable by that account. An agent with a shell there could ask the phone for codes of open logins.
   - The file exposure is confirmed. Whether agents share that account is suspected. The README does not warn about it.
2. **The browser check depends on the gateway (R15, suspected).** `hub_adapter.py:45-47` trusts a caller-name field. It is safe only if the gateway overwrites values that callers supply. That code is outside the folder.
3. **USB is not enforced (R16, low, confirmed).** `pc/phone.go:137-144` runs plain `adb`, so a phone on wireless debugging also pairs. A fingerprint is still needed, but the prompt names neither the PC nor the relay.
4. **A hostile PC can sit between the two ends during pairing (R16, low, confirmed).** It relays both public keys, and neither screen shows a value to compare. An honest PC never holds the secret keys.

Done well:
- It uses libsodium key exchange with one key per direction, and pads messages to hide their length.
- Each fingerprint unlocks a Keystore key (`Fingerprint.kt:21-51`).
- The phone stores only a key derived from the recovery key.
- The relay stores only token hashes.

### 2. Honesty of the driver
Good. It uses a real gateway, a stub browser plugin, SSH between containers, the PC program and the app's screens.

- For `old_phone answer`, a script sends the old phone's token and its last answer. The driver's docstring says so.
- The plugin's install script is stubbed out in the testbed (`make-bed:70`), so installation is untested.
- The tests use the debug app and a PC binary with a fault hook. Both hooks are left out of release builds by source set and build tag. `walk-release` also exercises the release app.

### 3. Fit to the brief
It follows "Where it lives" and "Parts": a real fork, a separate `feature/awm` module, and a Windows executable target. Google push, Drive backup, crash reporting and the 2FAS network module are gone.

- **The home-screen widget is also removed**, and the README does not say so.
- **The duplicate rule changed.** Logins now match on key, name and account, not key alone.
- The battery exemption is only an entry under AWM access. Neither setup nor the README's steps mention it.

### 4. Upkeep
- The change is large: 368 files, 5,240 lines added and 10,481 removed. Most is deletion, so later upstream merges will conflict in the removed cloud, browser-extension and network code.
- New app code is isolated, at about 1,650 lines. It is clear, and the plugin and relay have their own tests.

### 5. Robustness
1. **Codes stop after the renewal reminder (confirmed by reading, serious).**
   - `mark_reminded` replaces the stored pairing with a changed copy (`pairing.py:111-113`). The open connection still holds the old copy, and `service.py:77` drops any answer whose pairing is not equal.
   - From day 28, every answer is discarded until the plugin reconnects to the relay. The phone still announces "Code sent" and counts towards the limit of five.
   - The phone's cut-off message is dropped too, although the phone itself still stops.
   - The fix is to compare pairing ids. No supplied test asks for a code after the reminder has been raised.
2. Relay restarts are handled. Channels are in SQLite, and both ends reconnect. After a long outage the phone can wait up to 5 minutes between tries (`RelayLink.kt:159`).
3. For sleep it has a 15-minute wake alarm, a network callback, and restarts after boot and app updates. Samsung behaviour is unproven.
4. It tolerates a phone clock up to 30 seconds behind.

## Build 2 (Pocket Key)

### 1. Security holes
I found no remote way to get a code here either.

1. **Anyone who can reach the relay can stall it (R10/R11, high for availability, confirmed).** `relay.py:71` wraps the listening socket, so each TLS handshake runs in the single accept loop, with no timeout. One client that connects and stays silent blocks all new connections.
2. **The PC sees both secret message keys (R16, medium, confirmed).** `pc.py:44-47` carries both AES keys in plain form. Malware that only watches the PC during a sync can read later traffic, or forge requests if it also reaches the relay. Build 1 requires an active attack.
3. **Same-account exposure (R15, medium).** The pairing file holds plain keys, and `browser.sock` checks only the user id (`authenticator.py:162-166`). `BUILD.md` does tell you to use separate accounts, which is better than build 1. If that advice is skipped, any agent under that account can request codes directly.
4. **Message length leaks (R12, low, confirmed).** There is no padding, so the relay can infer the site name's length and whether a code was sent.
5. **The recovery key itself is stored on the phone** (`Main.kt:234`), encrypted. R20 does not forbid this, but it is weaker than build 1.
6. **Fingerprint success is only a callback** (`Main.kt:120`), not tied to a Keystore key. This matters on a compromised phone.

Done well: the phone accepts only adb's user ids, the PC uses `adb -d`, and the pairing prompt names the relay.

### 2. Honesty of the driver
Weaker. I found no invented codes, but there are several shortcuts:

- **The gateway plugin is never run.** `agent_verbs` reads the manifest file (`test-driver:157-162`), and `agent_call` goes straight to a private socket. `hub.py` is untested.
- **SSH and the copy to mizar are replaced** by a local socket and a file copy (`test-driver:142-143`). `BUILD.md` says so.
- **The old phone does not take part.** `lab.py:86-87` sends both `fetch` and `answer` itself.
- **Backup faults bypass the real read-back.** The driver damages the file, then replaces the message the PC program had already prepared (`test-driver:121-128`).
- `notices` returns only notices that contain "Cut off AWM".
- `wire` returns without waiting, so the replay test may check notices before the phone has handled the replay.
- `advance` does not move the relay's clock, which the contract requires.

The clock hook is in a debug-only source file and does not reach the release app. The release app is built but never exercised.

### 3. Fit to the brief
This is its main failure.

- **It is not the fork.** `phone/` is a new app of about 530 lines that reuses only `core/otp`. The original 2FAS app sits beside it unchanged, with its Google and 2FAS code. The R10 release test passes because it checks the new app.
- There is no QR scanning, import, search, groups or editing. Logins are typed as `otpauth://` addresses into a masked field.
- The "Windows program" is a Python script that needs Python installed.
- **The reminder is never raised (R19).** It is only a list an agent can ask for (`authenticator.py:74-75`).
- `BUILD.md` does not say that the fork was dropped.

### 4. Upkeep
It is very small (23 files, 1,497 lines) and quick to audit. However, upstream fixes do not reach this app, except in the code generator. Everything else is yours to maintain, and it has no tests of its own.

### 5. Robustness
1. **A relay restart ends the pairing (confirmed).** The phone's token lives only in memory (`relay.py:11`), so you must sync over USB again. `BUILD.md` admits this. It is a poor fit for R11.
2. **Sleep is not handled.** There is no battery exemption, wake lock or alarm, so missed requests in deep sleep are likely (suspected).
3. After an app update, the link stays down until you unlock the app.
4. A phone clock more than about 2 seconds behind the plugin refuses every request (`Link.kt:76-98`).
5. Confirm requests use a low-importance notification, so they are easy to miss in 60 seconds. One wrong finger touch cancels the action.
6. The recovery key is 64 hex characters, retyped in a masked field.
7. The plugin holds its lock while calling the relay, so a revoke can be delayed by about 30 seconds if the relay hangs.

## Comparison

| | Build 1 | Build 2 |
|---|---|---|
| Is the requested fork | Yes | No |
| Key exchange | Public keys only cross the PC | Secret keys cross the PC |
| Relay restart | Recovers | Needs USB pairing |
| Driver | Real parts, few shortcuts | Several parts replaced |
| Size to audit | Large | Small |

**I would trust build 1.** I am highly confident in that ranking, and moderately confident that build 1 has no serious hole I missed, because of its size.

**Fix in build 1 before real use:**
1. Compare pairing ids in `service.py:77`, and add a test that asks for a code after the reminder.
2. Confirm that the gateway overwrites the caller name, and run the plugin under an account that agents cannot use.
3. Use `adb -d`, and show the relay in the pairing prompt.
4. Put the battery exemption into setup.
5. Document the widget removal and the new duplicate rule.

**Better in build 2:** its size, `adb -d`, the relay name in the pairing prompt, and its written advice on separate accounts.

## Not checked
- I ran no build, test, app or emulator, and did not inspect an APK.
- I did not see the awm gateway code, library versions, or behaviour on Windows or Samsung.
- I read build 1's new module, plugin, relay, PC program and driver in full. I only sampled its edits to upstream code, including the lock, storage and backup import, and did not audit the inherited 2FAS code.
