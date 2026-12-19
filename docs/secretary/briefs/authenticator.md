# Brief: the authenticator

## Purpose & Contents

This is the one brief for both builders of the authenticator. It holds the goal, the required behaviour, the limits and how the two builds are judged. The reasons are in `../DECISIONS.md` § authenticator. Nobody starts until Tony approves this file.

## Goal

Tony gets an Android authenticator that he owns. It shows his sign-in codes, gives AWM a code when the secretary signs in for him, and survives a lost phone.

## Where it lives

- A new project, `authenticator`, starts as a fork of https://github.com/twofas/2fas-android at commit 4ad83b2b. The fork keeps the upstream history, so security fixes merge easily. The app stays under GPL-3.0.
- The AWM plugin, the relay and the PC program sit in their own top-level folder, `awm/`. They copy no code from the app or from any 2FAS repo.
- Builder one is Opus at medium effort, in scope `opus`. Builder two is gpt-6.3-astra at medium effort, in scope `astra`. Neither reads the other's scope, branch or messages.

## Parts

1. **App.** The fork, with its own name, icon, application id and signing key. Change as little upstream code as possible. Remove Google push, Google Drive backup, analytics, crash reports and every call to a 2FAS server.
2. **Plugin.** An awm plugin named `authenticator`, made to run on alcor. It asks the phone for a code and gives it only to the browser plugin.
3. **Relay.** A small service made to run on deneb. It passes encrypted messages between the phone and the plugin. The ntfy server is allowed here if it fits.
4. **PC program.** A Windows program for capella and lyra that runs the USB sync.

## Required behaviour

### Codes

- R1. The app makes TOTP and HOTP codes that match the test values in RFC 6238 and RFC 4226.
- R2. The app shows every code with no network.
- R3. The app opens only with the fingerprint or PIN. Setup keys are encrypted at rest with a key from the Android Keystore.

### Levels

- R4. Each login has a level: open, confirm or never. A new login starts as never.
- R5. Only the app sets a level, after a fingerprint. No message from AWM can read, set or suggest one.
- R6. An open login's code goes out with no tap. A quiet notification then shows the site, the time and a button that cuts AWM off.
- R7. A confirm login's code goes out only after a fingerprint on a screen that names the site.
- R8. A never login's code does not go out. AWM gets the same answer as for a login that does not exist.
- R9. After 5 automatic codes in 10 minutes, automatic codes stop until Tony uses his fingerprint. The phone keeps this count.

### Requests

- R10. The app holds its own connection to the relay over HTTPS on port 443. It does not depend on Google, Tailscale or a VPN.
- R11. The app knows two addresses for the relay and tries the second when the first fails. It reconnects after a reboot, a network change and sleep.
- R12. Requests and answers are encrypted and authenticated end to end between the app and the plugin. The relay can read neither the site nor the code. Use a well-known library. Invent no cryptography.
- R13. A request expires after 60 seconds. A repeated, altered or late request gets no code.
- R14. The app releases one code per request, never a setup key.
- R15. The plugin gives a code to the browser plugin alone. No agent-facing verb, log, error or event contains a code. `handles` and `secrets` do not exist yet, so a stub stands in for the browser.

### USB sync

- R16. The first pairing and each renewal happen over USB, and need a fingerprint on the phone. The keys of both ends are exchanged there, not through the relay.
- R17. A pairing lasts 35 days. Tony can choose up to 90 days at a sync. The phone and the plugin both enforce the end. After it, the app still shows codes.
- R18. Each sync renews the pairing, saves a backup, checks the backup and installs a newer build of the app if one exists. The phone and the PC both show the result or the step that failed.
- R19. The plugin raises a reminder 7 days before the pairing ends.

### Backup and recovery

- R20. The app makes a recovery key at first setup, shows it once for Tony to write down, and checks that he wrote it correctly. No PC, node or log ever holds it.
- R21. The backup is encrypted so that only the recovery key opens it on a new phone. The sync saves it on the PC and copies it to mizar, never to alcor.
- R22. The check in R18 reads the saved file back and proves on the phone that it opens and is complete.
- R23. A blank phone gets every login and level back from the backup and the recovery key, with no network. It needs a new pairing before AWM can ask it for a code.
- R24. One AWM command cuts a phone off at once. The old phone then gets no requests, and its answers are refused.

## Left out of this build

The USB travel kit, forwarding of texted codes, iPhone, Google push, the real `secrets` and `handles` plugins, and any deploy.

## Limits

- Use made-up accounts only. Never use a real login, phone, vault or Google account of Tony's.
- Do not touch deneb, alcor, capella, lyra or Tony's phone. Do not wake a machine.
- Build and test on altair in containers, with the Android emulator. Each builder takes at most 6 cores and 20 GB. Install nothing on the host.
- Commit to your own branch. Push no signing key or secret. Do not merge, deploy or publish.
- Start no other session. Ask Tony through `operations request_human` only when the brief cannot settle a question.

## Tests and judging

1. The design session writes acceptance tests for R1 to R24 before either builder starts. The tests call a small driver with fixed command names, which each builder supplies. A builder may add tests but may not change these.
2. A build that fails a test of R3 to R9, R12 to R17 or R20 to R24 is out, unless both fail it.
3. A fresh Opus and a fresh Astra each review both builds. Names and commit authors are removed first. They look for security holes, for a driver that fakes a result, for size of change against upstream and for clarity.
4. Tony tries the finalists with made-up accounts and picks one. The other branch is kept but not merged.
5. The phone test follows on the winner: USB with capella or lyra, battery and a week of staying connected on the Samsung. Real logins move over only after that, and Tony keeps his current authenticator until then.

## Report when done

State what works, which tests pass, what you could not test, the size of the change to upstream code, and the commands that build and run it.
