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

## Submit to Flathub (see "Flathub status" below first)

1. Fork https://github.com/flathub/flathub and branch from `new-pr`.
2. Add `app.nitebox.Nitebox.yml` and `cargo-sources.json`. In the
   manifest, swap the `type: dir` source for the `type: git` one (tag +
   commit of the release).
3. Open a pull request against `new-pr` and follow the review.

Verifying the app id on Flathub needs a file served from
`https://nitebox.app/.well-known/org.flathub.VerifiedApps.txt`.

## Flathub status

Not submitted. Flathub's rules say the manifest must be written without AI
tools, AI tools must not open or write the submission, AI-written app code
must be disclosed, and very new projects are usually turned down. See
https://docs.flathub.org/docs/for-app-authors/requirements. This manifest is
for local builds and the `.flatpak` file attached to each release
(`flatpak install --user Nitebox-<version>-x86_64.flatpak`).
