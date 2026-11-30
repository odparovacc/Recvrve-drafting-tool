# Releasing Recvrve

Installed copies update themselves (see "Updates" in the README). A release is a signed
setup program published in the public **odparovacc/recvrve-releases** repository; the
**Windows installer** workflow does all of it when a version tag is pushed.

## One-time setup

1. **The releases repository.** Create a public repository `odparovacc/recvrve-releases`
   with a README (it needs one commit for releases to be tagged on). It only ever holds
   releases: setups and their `latest.json`.

2. **The signing key.** From the repository root:

   ```sh
   cargo run --bin recvrve-release -- keygen
   ```

   It writes the public key to `installer/update-public-key.txt`: **commit it**; builds
   carry it and accept only updates signed with its private half. It prints the private key:
   - add it as the secret `RECVRVE_SIGNING_KEY` (this repository → Settings → Secrets and
     variables → Actions → New repository secret);
   - keep a copy somewhere safe, such as a password manager. Without it no update reaches
     installed copies again (they would need a new setup installed by hand); anyone with it
     can sign updates that installed copies accept. Never commit or share it.

3. **The publishing token.** GitHub → Settings → Developer settings → Fine-grained personal
   access tokens → Generate new token: resource owner `odparovacc`, repository access *Only
   select repositories* → `recvrve-releases`, permission *Contents: Read and write*. Add it
   as the secret `RELEASES_TOKEN` in this repository. Tokens expire: renew it before then
   (a failed "Publish the update" step says so).

## Making a release

1. Set the version in `Cargo.toml` (and the "Current version" line of the README), commit
   and push.
2. Tag it with the release notes as the tag message, which the app shows before
   installing:

   ```sh
   git tag -a v0.3.0 -m "Rename tabs
   Take back to any step in versus
   Updates install themselves"
   git push origin v0.3.0
   ```

3. The workflow builds the setup, signs it (`latest.json`) and publishes both as release
   `v0.3.0` of `recvrve-releases`. It stops if the tag doesn't match `Cargo.toml` or a
   secret is missing. Installed copies find it within six hours of their last look, or on
   their next start.

**Versus changes older copies can't follow:** set the repository variable
`UPDATE_MIN_VERSION` (Settings → Secrets and variables → Actions → Variables) to the first
version that works, before tagging. Older copies then ask to update before playing versus.
Clear it again once it no longer applies.

## When a release is bad

- Delete it (or mark it a pre-release) in `recvrve-releases`: the previous release is the
  latest again, so copies that haven't updated stop getting the bad one.
- Copies that already updated keep it until a newer version exists (an update never
  downgrades): fix it and release the next version.

## Testing updates on Windows

Copies installed before updates existed (0.2.1 and older, in Program Files) don't update
themselves: the first setup with updates is installed by hand once.

1. Install the old setup (0.2.1), make a save and change a setting.
2. Run the new setup: it offers to remove the old copy (one Windows permission prompt),
   installs to `%LOCALAPPDATA%\Programs\Recvrve` without one, and the save and setting are
   still there. File associations and `recvrve://` links still work.
3. Release a version newer than the installed one (as above). In the app, Settings (⚙) → View ▾ →
   Updates → **Check for updates**: **Update ready** appears in the top bar (Automatic).
4. **Restart now**: every window closes, and the new version opens a few seconds later
   (its window title shows the version).
   Without Restart now, closing the app installs it, and the next start is the new version.
5. If something fails: `%LOCALAPPDATA%\Recvrve\updates\setup.log` is the setup's log.
