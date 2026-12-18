# Flatpak

`app.nitebox.Nitebox.yml` builds Nitebox and libmpv from source on the
freedesktop runtime. Full codec support comes from the runtime's
codecs-extra extension.

## Build locally

```sh
packaging/flatpak/update-sources.sh
flatpak install flathub org.freedesktop.Sdk//25.08 org.freedesktop.Sdk.Extension.rust-stable//25.08
flatpak-builder --user --install --force-clean build-flatpak packaging/flatpak/app.nitebox.Nitebox.yml
flatpak run app.nitebox.Nitebox
```

The **Flatpak** workflow (Actions tab, run by hand) does the same and
uploads a `.flatpak` bundle.

## Submit to Flathub

1. Fork https://github.com/flathub/flathub and branch from `new-pr`.
2. Add `app.nitebox.Nitebox.yml` and `cargo-sources.json`. In the
   manifest, swap the `type: dir` source for the `type: git` one (tag +
   commit of the release).
3. Open a pull request against `new-pr` and follow the review.

Verifying the app id on Flathub needs a file served from
`https://nitebox.app/.well-known/org.flathub.VerifiedApps.txt`.
