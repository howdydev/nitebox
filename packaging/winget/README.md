# winget

`manifests/` holds the first submission to
[microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs) (package
`Nitebox.Nitebox`), in the same folder layout.

After it is accepted, each `v*` release updates winget by itself: the
`winget` job in `.github/workflows/release.yml` opens the update PR with
[winget-releaser](https://github.com/vedantmgoyal9/winget-releaser). It
needs the `WINGET_TOKEN` secret (a classic GitHub token with `public_repo`)
and a fork of winget-pkgs on the same account; without the secret the job
is skipped.
