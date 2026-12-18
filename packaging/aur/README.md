# AUR

`PKGBUILD` repackages the release `.deb` as `nitebox-bin`. It needs a
release that has the Linux files: set `pkgver` to the first version
released with them.

Publish once with an AUR account and SSH key:

```sh
git clone ssh://aur@aur.archlinux.org/nitebox-bin.git
cp PKGBUILD nitebox-bin/ && cd nitebox-bin
updpkgsums && makepkg --printsrcinfo > .SRCINFO
git add PKGBUILD .SRCINFO && git commit -m "nitebox-bin 0.4.0" && git push
```
