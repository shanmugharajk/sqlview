# Releasing sqlview

`cargo xtask release` builds the shipping app, signs it, and packs it into `target/dist/sqlview-<version>.dmg`, with a shortcut to Applications to drag it onto. Without any setup it signs **ad hoc**: the app runs on the Mac that built it, but other Macs refuse it, and the Keychain asks again after every build. A release for other people needs a Developer ID signature and notarization.

## Once: set up signing and notarization

This needs an Apple Developer account.

1. **A Developer ID Application certificate.** Create it in Xcode (Settings → Accounts → Manage Certificates → +) or on the developer site, so it's in your login keychain. Its name looks like `Developer ID Application: Your Name (TEAMID)`; `security find-identity -v -p codesigning` lists it.
2. **A notarization profile.** Store your credentials for `notarytool` in the keychain once, under a name of your choosing:

   ```sh
   xcrun notarytool store-credentials sqlview-notary \
       --apple-id you@example.com --team-id TEAMID
   ```

   It asks for an app-specific password (made at appleid.apple.com).

## Each release

```sh
SQLVIEW_SIGNING_IDENTITY="Developer ID Application: Your Name (TEAMID)" \
SQLVIEW_NOTARY_PROFILE=sqlview-notary \
cargo xtask release
```

It signs with the hardened runtime and a secure timestamp, checks the signature, builds the disk image, sends it to Apple's notary service, waits for the verdict and staples the ticket to the image, so it opens offline too.

Before publishing:

- `scripts/check-budgets.sh` passes (startup is a known ~5 ms over).
- The screenshot test passes: `cargo test --release -p sqlview --test screens`.
- The version in the workspace `Cargo.toml` is bumped.

Then attach the `.dmg` to a GitHub release.

## Why signing matters beyond Gatekeeper

macOS ties Keychain access to the app's signature. An ad hoc signature changes with every build, so each build asks for the saved Postgres passwords again; a Developer ID signature stays the same across releases, so the Keychain asks once.
