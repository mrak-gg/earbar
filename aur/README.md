AUR packages, not submitted yet: `earbar` builds from source, `earbar-bin` installs the package from the GitHub release.

New version: raise it in `Cargo.toml` and `packaging/PKGBUILD`, run `cargo build` to update `Cargo.lock`, commit, then push a `v…` tag. Once the release is up, raise `pkgver` in both PKGBUILDs here and run in each folder:

    updpkgsums && makepkg -f && makepkg --printsrcinfo > .SRCINFO
