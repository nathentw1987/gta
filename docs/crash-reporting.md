# Automatic crash-log reporting

Larp can submit a previous run's text crash log to the public `gh` issue tracker. It uses the GitHub CLI already installed and authenticated by the user; it does not upload ZIP archives or require a separate token.

## Explicit opt-in

From the Larp package folder, run:

```powershell
./bin/larp.exe crash-reporting --enable
```

This creates `crash-reporting.ini` in the Larp package root. To revoke consent:

```powershell
./bin/larp.exe crash-reporting --disable
```

The setting is disabled unless the user runs `--enable`. The next actual game launch checks for a `crashes.log` left by an earlier run and attempts submission before registering the new run's crash logger.

## What is sent

- Only the latest 32 KiB of `crashes.log`, as text in the GitHub issue body.
- The current Larp version and operating-system/architecture identifiers.
- A BLAKE3 content fingerprint used to avoid re-sending unchanged log contents.

The current user's home-directory paths are redacted. `play.log`, ZIP files, settings, environment variables, and game files are not included. The report is **public**, so enabling this feature is consent to publish the redacted crash log in `larpcity/larp`.

If an open issue already has the same content fingerprint, the report is added as a comment instead of creating another issue. A local marker next to `crashes.log` prevents repeated submission of the same unchanged log from that installation.

## Requirements and failure handling

- `gh` must be available on `PATH` and authenticated for `github.com`.
- The authenticated account must be allowed to create or comment on issues in `larpcity/larp`.
- If GitHub is unavailable, authentication is missing, or the account lacks permission, the game still starts. The failure is logged locally and the report is retried on a later launch.
- Each GitHub CLI operation has a 12-second timeout. The game never waits indefinitely for network access.

This first implementation intentionally sends only plain text. ZIP upload, `play.log` submission, and any separate external storage transport are out of scope.
