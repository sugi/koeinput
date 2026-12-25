# Release steps

A release is a tag `vX.Y.Z`. CI builds the packages for every target and creates a draft GitHub release; you review and publish it.
Until you publish it, only people with write access to the repository can see the draft.

## Before you tag

1. Merge the work you want into `main`.
2. Set the new version in these places (`scripts/make-orig` takes the version from `debian/changelog`):
   - `Cargo.toml`: `workspace.package.version` (build once so `Cargo.lock` follows);
   - the `koeinput-dbus-api = { version = "..." }` dependency lines in `crates/cli/Cargo.toml` and `crates/daemon/Cargo.toml`;
   - `addon/CMakeLists.txt`: `project(fcitx5-koeinput VERSION ...)`;
   - the man page date in `crates/cli/src/main.rs` (`.date("YYYY-MM")`);
   - `debian/changelog`: a new entry `X.Y.Z-1` at the top, in the same format as the existing one;
   - `packaging/rpm/koeinput.spec`: `Version:` (keep `Release: 1%{?dist}`) and a `%changelog` entry;
   - `packaging/arch/PKGBUILD`: `pkgver=` (keep `pkgrel=1`).
   The committed PKGBUILD pins the SHA-256 of the sherpa-onnx archive and uses `SKIP` for the main and vendor orig tarballs, because the main tarball contains the PKGBUILD itself and both change with commits and `Cargo.lock`.
   `scripts/build-arch` fills in the real sums on a copy with `updpkgsums` before `makepkg`.
3. Update the version in the file names in `README.md` and `README.ja.md`.
4. If the sherpa-onnx pin changed, follow "sherpa-onnx libraries" in [development.md](development.md) first.
5. Commit the version bump, push, and wait for green CI.
6. Optionally build locally before you tag (each takes a while):

   ```sh
   nice -n 10 scripts/make-orig
   nice -n 10 scripts/build-deb && scripts/test-deb trixie
   nice -n 10 scripts/build-rpm fedora44 && scripts/test-rpm fedora44
   nice -n 10 scripts/build-arch && scripts/test-arch
   ```

   One Debian package build serves all Debian and Ubuntu systems. `scripts/test-deb` also takes `forky`, `sid`, `noble` (Ubuntu 24.04) and `resolute` (Ubuntu 26.04).
   Builds run without network from the orig tarballs. Each build runs `scripts/check-no-gpl` on the files that go into the package, before they are stripped.
   Each build also makes debug packages: `-dbgsym` (`.ddeb`) for Debian and Ubuntu, `-debuginfo` and `-debugsource` on Fedora, and `-debug` on Arch. They are for local debugging; a release uploads only the two user packages per target.
   [Packages](development.md#packages) in the development notes describes the scripts and their checks.

## Tag

Tag only after the version bump is pushed and CI is green.

```sh
git tag -a vX.Y.Z -m "KoeInput X.Y.Z"
git push origin vX.Y.Z
```

The tag must match the upstream version in `debian/changelog`; `release.yml` checks that. The install test checks that `Cargo.toml` has the same version.

## What CI does

`.github/workflows/release.yml` runs on a `v*` tag and on manual dispatch. All jobs run the repository's scripts on `ubuntu-24.04` runners with rootless podman.

1. **Orig tarballs**: `scripts/make-orig` makes the three orig tarballs from a full clone and uploads them as the workflow artifact `orig`.
   On a tag, the job stops when the tag is not `v` followed by the upstream version in `debian/changelog`.
   The RPM spec's `Source0` to `Source2` are release download URLs under that tag, with these file names.
2. **Packages**: a matrix over the three targets (`deb`, `fedora44`, `arch`). Each job:
   - downloads the orig tarballs into `target/deb/`. They match HEAD, so the build scripts use them instead of making new ones, and every target builds from the same tarballs;
   - runs the build script of its format: `scripts/build-deb`, `scripts/build-rpm fedora44` or `scripts/build-arch`. The Fedora and Arch jobs then run the install test, `scripts/test-rpm fedora44` or `scripts/test-arch`;
   - fails when the install test passed with warnings. On your machine, a test where fcitx5 cannot run without a display passes with a warning and leaves the addon load unchecked; a release needs that check;
   - uploads the two packages that users install as the artifact `packages-<target>`. The debug symbol packages (`-dbgsym`, `-debuginfo`, `-debugsource`, `-debug`) stay out.

   A failed target does not stop the others.
3. **Install test**: one job for each of `trixie`, `forky`, `sid`, `noble` and `resolute`. It runs `scripts/test-deb` with the packages of the target `deb`, and also fails when the test passed with warnings.
4. **Draft release**: on a tag push only, after all of these jobs have passed. It runs in the GitHub environment `release`, which holds the signing key. The job:
   - collects the 6 packages and the three orig tarballs;
   - writes `SHA256SUMS` over them;
   - signs the index of the [apt repository](#the-apt-repository) with `scripts/make-apt-index`, and installs from it with `scripts/test-apt trixie`;
   - creates a draft release for the tag from these files and the three index files, with `gh release create --draft`. It never publishes the release.

   If a release for the tag already exists, the job stops. Delete the draft on GitHub, then run the job again.

A manual dispatch, from a branch or a tag, builds and tests the packages and uploads them as workflow artifacts only. It makes no apt index, because it does not get the key. GitHub starts a manual run only when `release.yml` is on `main`; the run then uses the workflow file of the branch you name:

```sh
gh workflow run release.yml --ref main
gh run list --workflow release.yml    # wait for the run to finish
gh run download <run-id>
```

The artifacts are kept for 7 days. They are for checking a build; a release keeps its own copies of the files.

Only the draft release job can write to the repository (`contents: write`); the other jobs can only read it.

## After the build

1. Open the draft release on GitHub and check the file list: two packages for each of the three targets (no debug packages), the three orig tarballs, `SHA256SUMS`, and the index files `Packages`, `InRelease` and `koeinput.asc`. Do not publish without the three index files: `apt update` would fail for every apt user.
2. Download `SHA256SUMS` and the packages and run `sha256sum -c SHA256SUMS`.
3. Install one package set on a real machine and dictate once.
4. Write the release notes, then publish the draft as the latest release, not as a pre-release. apt users get only the latest release.
5. Check the run of `apt-check.yml` that starts now. It runs the apt commands of `README.md` on all five systems.

`apt-check.yml` also runs every week, because Debian testing and unstable change between two releases. When it fails on forky or sid, decide whether to drop that system or to build one index per system ([design](superpowers/specs/2026-12-25-apt-repository-design.md), section 1).
GitHub turns weekly runs off after 60 days without activity in the repository; turn them on again on the Actions page.

When a published version is broken, publish a new version. Do not delete a published release: users who already ran `apt update` keep its index, and their `apt upgrade` fails with a 404 error until a newer release is out.

## The apt repository

The latest release is the apt repository. Its URL is `https://github.com/sugi/koeinput/releases/latest/download`, and `Packages` and `InRelease` are next to the packages. GitHub leads this URL to the newest published release, so publishing a draft is what gives apt users the new version.

The index is signed with one key:

- RSA 4096, no expiry date, no passphrase, named `koeinput package signing`, fingerprint `F9772E6529D19DD4C30816FA05F6C39581874ABC`;
- the public key is `packaging/apt/koeinput.asc`. Users fetch it from the release;
- the secret key is in two places: the secret `APT_SIGNING_KEY` of the GitHub environment `release`, and 1Password, together with the revocation certificate. The environment must keep its deployment rule "tags `v*` only", so that no other job gets the key.

`scripts/make-apt-index` stops the release when the secret key does not belong to the public key.

Do not change these, because every user would have to act:

- the URL and the name `koeinput.asc`;
- the key;
- `Origin`, `Label` and `Suite` in `InRelease`: apt asks for confirmation when they change.

When the secret key leaks: make a new key, replace the secret and `packaging/apt/koeinput.asc`, publish a new release, and ask all users to run the `curl` command of the README again.

## Not part of this process

Uploading to distribution archives (Debian, Fedora, AUR), and signing the RPM and Arch packages.
