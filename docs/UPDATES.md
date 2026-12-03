# Updates

Lobster updates itself from this project's GitHub releases. Every update file is **signed**, and Lobster refuses anything that isn't signed by one of the project's keys.

## What the user sees

- A minute after Lobster starts, and then once a day, it checks for a newer release.
- If there is one, a small window shows the version, the release notes and three buttons: **Update now**, **Later** (asks again at the next start) and **Skip this version**.
- **Update now** downloads the file (it resumes if the connection drops), checks the signature, then offers **Restart now** or **Restart later**. *Restart later* installs the update when Lobster is closed. Tabs come back after the restart.
- Right-click the Lobster logo (top right) → **Check for updates…** to check by hand. Automatic checks can be switched off in the update window.

## Which installs it covers

| Install | Updated by |
| --- | --- |
| AppImage (including `~/Applications/Lobster_Browser.AppImage` from `install-local.sh`) | Lobster: the file is replaced |
| Tarball, unpacked in a folder the user can write to | Lobster: the folder is replaced |
| Tarball in a folder the user can't write to (e.g. `/opt`) | The update window links to the release instead |
| Snap | The Snap Store |

## How it works

1. **DSH** (`dsh/crates/updater`) asks the GitHub API for the project's releases and picks the newest one with a `v1.2.3` tag (pre-releases count while Lobster is below 1.0).
2. It only offers a version **newer than its own**: no downgrades.
3. It downloads the file for this install (`Lobster_Browser-<ver>-x86_64.AppImage` or `lobster-<ver>-linux-x86_64.tar.xz`) from `github.com/quietbytehq/LoboBrowser/releases/download/…` only, next to the install, plus `<file>.minisig`.
4. It checks the file with **minisign** (Ed25519) against the public keys compiled into DSH (`dsh/crates/updater/keys/`). The signature's trusted comment must be exactly `lobster-update file=<file> version=<ver>`, so a genuine signature can't be reused for another file or version. A file that fails is deleted.
5. The verified file is **staged** (`.Lobster_Browser-<ver>-x86_64.AppImage.staged`, or `lobster.new/`). Nothing in use is touched yet.
6. When Lobster quits, a small shell script waits for the browser process to end, moves the staged update into place and, on *Restart now*, starts it.

The browser never decides what to install: DSH fetches the release list itself, so a web page or the add-on can't point it at another file.

## The keys

| Key | Where the secret half lives | Used for |
| --- | --- | --- |
| **Main** | Only as the `MINISIGN_KEY` secret of the `release-signing` environment on GitHub | Every release, by the *Sign release* workflow |
| **Rescue** | Offline: on paper or in a password manager, protected by a passphrase | Only if the main key is lost or leaked |

Both public halves are in `dsh/crates/updater/keys/` and are built into every release. Release builds stop if they are still placeholders.

## One-time setup (done once by the maintainer)

On any Linux machine with `minisign` and an authenticated `gh`:

```sh
sudo apt install minisign
cd ~/projects/quietbyte/LoboBrowser

# 1. Main key: no passphrase (it lives only in GitHub's secret store).
minisign -G -W -p dsh/crates/updater/keys/lobster-main.pub -s /tmp/lobster-main.key

# 2. Create the environment on GitHub: Settings → Environments → New environment
#    "release-signing" → Required reviewers: yourself. Then store the key in it:
gh secret set MINISIGN_KEY -R quietbytehq/LoboBrowser --env release-signing < /tmp/lobster-main.key
shred -u /tmp/lobster-main.key

# 3. Rescue key: with a passphrase. Save the .key file's contents somewhere offline
#    (print it, or put it in your password manager), then delete it.
minisign -G -p dsh/crates/updater/keys/lobster-rescue.pub -s /tmp/lobster-rescue.key
cat /tmp/lobster-rescue.key      # copy this text to paper / password manager
shred -u /tmp/lobster-rescue.key

git add dsh/crates/updater/keys/*.pub && git commit -m "Update signing keys" && git push
```

## Each release

1. Build on the build machine as usual (`~/build-release.sh`).
2. Create the GitHub release with the AppImage, `.zsync` and tarball, as before.
3. GitHub runs **Sign release** and waits for your approval (Actions tab, or the e-mail GitHub sends). Approve it; it attaches the `.minisig` files.
4. Lobster offers the update to users once the `.minisig` files are there. To sign an older tag again: Actions → *Sign release* → *Run workflow* with the tag.

## If the main key is lost or leaked

1. Make a new main key and store it in the `MINISIGN_KEY` secret (steps 1–2 above).
2. Put the new `lobster-main.pub` in the repo, build a release.
3. Sign **that one release** by hand with the rescue key, on an offline machine:
   `minisign -S -s rescue.key -m <file> -x <file>.minisig -t "lobster-update file=<file> version=<ver>"`
   and upload the `.minisig` files. Every Lobster accepts it, because it trusts the rescue key, and from then on trusts the new main key.
4. If the rescue key itself was used this way, make a new rescue key for the next release too.
