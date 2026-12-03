# Update signing keys (public halves)

Lobster only installs an update whose file is signed by one of these keys.

- `lobster-main.pub`: used by the "Sign release" GitHub Actions job. Its secret half
  is the `MINISIGN_KEY` secret of the `release-signing` environment and exists nowhere else.
- `lobster-rescue.pub`: kept offline (paper / password manager, protected by a passphrase).
  Used only if the main key is lost or misused, to sign one release that changes the keys.

A release build refuses to package while either file still says `PLACEHOLDER`
(see `browser/scripts/assemble-distribution.sh`). See docs/UPDATES.md.
