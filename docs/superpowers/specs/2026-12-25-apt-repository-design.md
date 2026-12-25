# apt repository on GitHub Releases

Status: approved by the user, 2026-12-25.

Background decisions are in [decisions.md](../../decisions.md). This changes parts of the [M5 spec](2026-10-18-m5-release-design.md).

## Goal

Users of Debian 13, Debian testing (forky) and unstable (sid), Ubuntu 24.04 and Ubuntu 26.04 on amd64 fetch the public key and add one apt line, the same for all of them. Then `apt install koeinput fcitx5-koeinput` installs KoeInput and `apt upgrade` updates it.

Done when:

- a release tag makes a draft release that holds the two `.deb` files, a signed apt index and the public key;
- publishing the draft is the only step that brings the new version to apt users;
- the packages pass the install test on all five systems;
- the READMEs give the apt line, and `release.md` describes the key and the release steps.

Out of scope: arm64, dnf and pacman repositories, signing the RPM and Arch packages, older versions in the index, nightly builds.

## 1. Approach

**Decided** (user, 2026-12-25): the method of [comieye](https://github.com/sugi/comieye), with one package set for all systems.

```
deb [signed-by=/usr/share/keyrings/koeinput.asc] https://github.com/sugi/koeinput/releases/latest/download ./
```

Users fetch the key once with `curl` from the same address (`.../koeinput.asc`) into `/usr/share/keyrings/`.

`releases/latest/download/<file>` always leads to the files of the newest published release. The release itself is the repository: a flat one, with the index files next to the packages.

This URL can hold only one index, and apt takes the highest version in it. So all systems must share one build. It is made on Ubuntu 24.04, the oldest of them.

Tested on 2026-12-25 in fresh podman containers of all five systems, with the Ubuntu 24.04 build (version `0.1.0-1~noble1`) in a signed local repository: install, transcription with parakeet-ja, daemon start over D-Bus with the model, addon load in fcitx5, upgrade and removal all passed. The packages of the changed build script (section 2) go through the same test again.

Rejected:

- GitHub Pages: it could keep one build per system, but needs a deployment and four indexes, and no system needs its own build today.
- One fixed release tag per system: the files are replaced one after another, so `apt update` can fail during an update.

Accepted limits:

- If forky or sid gets an fcitx5 with an incompatible library version, apt refuses the install there. A separate build would then need another URL. The soname has not changed between fcitx5 5.0.5 and 5.1.25.
  When the weekly check (section 4) fails on forky or sid for this reason, decide between dropping that system and moving to one index per system.
- Only the newest version is available through apt. After a new release, a computer with an old package list gets a "not found" error until the next `apt update`.
- Three things are hard to change after the first release: the URL and the key, because every user has them on their computer, and the `Origin`, `Label` and `Suite` in `InRelease`, because `apt-get update` stops until the user accepts a change of these.

## 2. Packages

- `scripts/build-deb` takes no argument and builds in the Ubuntu 24.04 image. The output goes to `target/deb/out/`.
- The version is the one in `debian/changelog`, `0.1.0-1`, without `~noble1`. The local changelog entry goes away. File names then have no `~`, which matters because GitHub renames release files with special characters.
- The Containerfiles `deb-trixie`, `deb-forky` and `deb-resolute` go away. `deb-noble.Containerfile` becomes `deb.Containerfile`.
- The changelog names the distribution `unstable`, which lintian on Ubuntu rejects (`bad-distribution-in-changes-file`), so that tag is suppressed: the packages are not uploaded to Ubuntu.
- lintian runs in the same image, with `spelling-error-in-binary` suppressed as in the noble build today. `debian/koeinput.lintian-overrides` has only overrides for that tag, so it goes away.
- `scripts/test-deb trixie|forky|sid|noble|resolute` stays. Every name now tests the same packages in the container of that system, and the logs are `target/deb/out/test-<name>.log`.

## 3. Index and signature

New files:

- `packaging/apt/koeinput.asc`: the public key. The user makes the key; its secret part never enters the repository.
- `scripts/make-apt-index FOLDER`: makes `Packages` and `InRelease` for the `.deb` files in FOLDER and copies the public key into it.
  - It reads the secret key from the environment variable `APT_SIGNING_KEY` and imports it into a temporary GnuPG directory, which it deletes at the end.
  - `Origin` and `Label` are `koeinput`, `Suite` is `stable`, `Architectures` is `amd64`.
  - It stops unless FOLDER holds exactly the two packages, both for amd64 and with the same version.
  - It verifies `InRelease` against `koeinput.asc`, so a secret key that does not match the public one stops the release.
- `scripts/test-apt NAME [FOLDER]`: runs the apt commands of `README.md` in a container of one system and checks what they installed. With FOLDER, that folder takes the place of the published release.
- `scripts/test-make-apt-index`: tests both scripts with throwaway keys and small stand-in packages. It checks that apt refuses the repository after `Packages` was changed. CI runs it on every push.

Key: RSA 4096, no expiry date, no passphrase, named `koeinput package signing`. There is no separate subkey: apt users would have to fetch a new key file by hand in either case.
The secret key is in two places: the secret `APT_SIGNING_KEY` of the GitHub environment `release`, which only jobs of `v*` tags can use, and a backup in the user's 1Password together with the revocation certificate.

## 4. Release workflow

`release.yml` changes:

- **Packages**: the four Debian and Ubuntu entries become one, `deb`. It builds once and uploads the packages.
- **Install tests** (new): a matrix over the five systems, each with the packages of the `deb` job. The Fedora and Arch jobs keep building and testing in one job.
- **Draft release**: runs on a tag, after all of these passed, in the environment `release`. It checks out the repository for the scripts and the public key, then
  1. collects 6 packages and the three orig tarballs and writes `SHA256SUMS`;
  2. puts the two `.deb` files in a folder of their own and runs `scripts/make-apt-index`, the only step that gets the key;
  3. runs `scripts/test-apt trixie` on that folder;
  4. creates the draft with all files, including `Packages`, `InRelease` and `koeinput.asc`.

A draft is not visible at `releases/latest/download`, so apt users see the new version when the user publishes it. All files of a release appear at once, so index and packages always match.
The user must publish it as the latest release, not as a pre-release. `apt-check.yml` fails when the release just published is not the latest one.

New workflow `apt-check.yml`: runs the commands of the README in containers of all five systems, against the published release. It runs when a release is published, every week, and by hand. It does nothing while there is no published release. The weekly run finds changes in forky and sid between releases; GitHub turns weekly runs off after 60 days without repository activity.

A manual dispatch builds and tests as before. It makes no index, because it has no access to the key.

## 5. Errors

| Case | What happens |
|---|---|
| The secret is missing or does not match the public key | `make-apt-index` stops; no draft is made |
| A system fails its install test | no draft is made |
| A published release lacks the index | `apt update` fails for all users. The job creates the draft in one step with all files, and `release.md` says to check for the three files before publishing |
| The published version is broken | publish a new version. Do not delete the release: users who already ran `apt update` keep its index, and their `apt upgrade` fails with a 404 error until a newer release is out |
| The secret key leaks | make a new key and release, and ask all users to fetch the new key file |

## 6. Documentation

- `README.md`, `README.ja.md`: the apt line first, the `.deb` download second, without the table of versions per system.
- `docs/release.md`: the key (how it was made, where it is kept), the new jobs, the files to check in the draft, the settings of the environment `release`, and the result of `apt-check.yml` to look at after publishing.
- `docs/development.md`: the single build and the new scripts.
- `docs/decisions.md`: the new decision, which replaces the per-system builds of 2026-10-22.
- `docs/status.md`: the current state. It still calls the GitHub repository private; it is public now.

## 7. Before the first release

The user:

1. makes the key and stores the backup in 1Password;
2. creates the GitHub environment `release` with the deployment rule "tags `v*` only", then stores the secret in it. Without this rule, GitHub would create the environment unprotected at its first use;
3. gives the public key file, which is committed as `packaging/apt/koeinput.asc`;
4. pushes the tag and publishes the draft.

Until the public key is there, the scripts are tested with a throwaway key.
