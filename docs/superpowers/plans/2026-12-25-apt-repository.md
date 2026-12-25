# apt Repository Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Debian and Ubuntu users install and update KoeInput with apt, from the files of the latest GitHub release.

**Architecture:** One package build on Ubuntu 24.04 serves five systems. The release workflow signs a flat apt index over the two packages and puts it into the draft release; `releases/latest/download` is the repository URL. A separate workflow runs the README commands against the published release.

**Tech Stack:** POSIX sh, podman, apt-ftparchive, GnuPG, GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-12-25-apt-repository-design.md`

**Execution:** in one session, on the branch `apt-repository`. The tasks are few, and three of them build on the same scripts.

The code below was run in a scratch clone on 2026-12-25: the build, lintian, `scripts/test-make-apt-index`, and `scripts/test-deb` and `scripts/test-apt` on all five systems passed. actionlint found no error in the workflows; they have not run on GitHub.

## Global Constraints

- amd64 only. Systems: `trixie`, `forky`, `sid`, `noble`, `resolute`.
- Package version `0.1.0-1`, without a suffix for the system.
- URL `https://github.com/sugi/koeinput/releases/latest/download`, key file `koeinput.asc`; `Origin` and `Label` `koeinput`, `Suite` `stable`.
- The secret key is only in the step that signs. Tests use throwaway keys. Never print a secret key.
- No tag, no push and no published release: these are the user's steps.
- Docs in plain English, `README.ja.md` in plain Japanese. Commit messages in English with the `Co-Authored-By` trailer.
- Podman jobs run at nice 10.

## Review Focus

1. The secret does not belong to the public key: no `InRelease` may remain, and the release job must stop (Task 2, `refuses "another key"`).
2. The packages and the index do not match: apt must refuse them (Task 2, changed `Packages`).
3. The README commands contain a mistake: the test runs the README text itself (Task 2, `scripts/test-apt`).
4. A folder with a missing package or two versions: no index (Task 2, `refuses "a missing package"` and `"different versions"`).
5. A release is published as a pre-release, or is not marked as latest: apt users do not get it, so `apt-check.yml` must fail (Task 3, Step 2). Without any release, the weekly run must pass without testing.

---

### Task 1: One Debian package build

**Files:**
- Create: `scripts/lib/deb-images.sh`
- Modify: `scripts/build-deb`, `scripts/test-deb`
- Rename: `packaging/containers/deb-noble.Containerfile` to `packaging/containers/deb.Containerfile`
- Delete: `packaging/containers/deb-{trixie,forky,resolute}.Containerfile`, `debian/koeinput.lintian-overrides`

**Interfaces:**
- Produces: `scripts/build-deb` (no argument) writes `target/deb/out/{koeinput,fcitx5-koeinput}_<version>_amd64.deb`; `scripts/test-deb NAME` tests them and writes `target/deb/out/test-NAME.log`; `deb_image NAME` prints the container image or returns 1.

- [ ] **Step 1: Add the image list**

`scripts/lib/deb-images.sh`:

````
# The systems that share one build of the Debian packages, sourced by
# scripts/test-deb and scripts/test-apt.
deb_image() {
  case $1 in
    trixie | forky | sid) echo "docker.io/library/debian:$1" ;;
    noble) echo docker.io/library/ubuntu:24.04 ;;
    resolute) echo docker.io/library/ubuntu:26.04 ;;
    *) return 1 ;;
  esac
}
````

- [ ] **Step 2: Move and delete files**

```sh
git mv packaging/containers/deb-noble.Containerfile packaging/containers/deb.Containerfile
git rm packaging/containers/deb-trixie.Containerfile packaging/containers/deb-forky.Containerfile packaging/containers/deb-resolute.Containerfile debian/koeinput.lintian-overrides
```

In `packaging/containers/deb.Containerfile`, remove the comment line about `libdistro-info-perl` and the package itself: `dch` is no longer used.

- [ ] **Step 3: Change the two scripts**

````diff
diff --git a/scripts/build-deb b/scripts/build-deb
index 5c0bb69..b010420 100755
--- a/scripts/build-deb
+++ b/scripts/build-deb
@@ -1,14 +1,12 @@
 #!/bin/sh
-# Builds the Debian packages for one distribution and checks them with lintian.
+# Builds the Debian packages and checks them with lintian. One build serves Debian
+# 13, testing and unstable, and Ubuntu 24.04 and 26.04, so it runs on the oldest of
+# them, Ubuntu 24.04.
 # The build runs in a podman container without network, from the orig tarballs in
 # target/deb/ (made by scripts/make-orig when missing) and the debian/ directory of
 # the work tree. Packages, the source package, the build log and the lintian output
-# go to target/deb/<dist>/.
-# The trixie (Debian 13), noble (Ubuntu 24.04) and resolute (Ubuntu 26.04) builds
-# add a local changelog entry in the container, so their packages are version
-# <version>~<dist>1, which sorts before the forky build's <version>; the committed
-# debian/changelog stays as it is. The forky build is also the build for sid.
-# Usage: scripts/build-deb trixie|forky|noble|resolute
+# go to target/deb/out/.
+# Usage: scripts/build-deb
 set -eu
 root=$(cd "$(dirname "$0")/.." && pwd)
 cd "$root"
@@ -17,13 +15,10 @@ die() {
   echo "scripts/build-deb: $*" >&2
   exit 1
 }
-case "${1:-}" in
-  forky) dist=$1 suffix= ;;
-  trixie | noble | resolute) dist=$1 suffix="~$1" ;;
-  *)
-    echo "usage: scripts/build-deb trixie|forky|noble|resolute" >&2
-    exit 2 ;;
-esac
+[ $# -eq 0 ] || {
+  echo "usage: scripts/build-deb" >&2
+  exit 2
+}
 
 # Files outside debian/ come from the orig tarball, which is HEAD; uncommitted
 # changes there would silently be left out of the build.
@@ -68,22 +63,20 @@ sum=$(sha256sum "target/deb/$base.orig-sherpaonnx.tar.bz2" | cut -d' ' -f1)
   die "target/deb/$base.orig-sherpaonnx.tar.bz2 has SHA-256 $sum, not the pinned $SHERPA_ONNX_SHA256"
 scripts/check-vendor-copyright "target/deb/$base.orig-vendor.tar.xz"
 
-containerfile=packaging/containers/deb-$dist.Containerfile
-image="localhost/koeinput-deb-$dist:$(sha256sum "$containerfile" | cut -c1-12)"
+containerfile=packaging/containers/deb.Containerfile
+image="localhost/koeinput-deb:$(sha256sum "$containerfile" | cut -c1-12)"
 if ! podman image exists "$image"; then
   nice -n 10 podman build -t "$image" -f "$containerfile" packaging/containers
 fi
 
-# lintian 2.117 on Ubuntu 24.04 still reports spelling-error-in-binary (later
-# versions mark it experimental), and it finds other words than the newer versions
-# that debian/koeinput.lintian-overrides was written for: "wtH", which is bytes of
-# machine code, but not "preceeding", which the rustc 1.91 build places directly
-# before another string. lintian then warns about the unused override for it
-# (mismatched-override).
+# - spelling-error-in-binary: lintian 2.117 on Ubuntu 24.04 finds bytes of machine
+#   code and strings of the prebuilt libraries; later versions mark it experimental.
+# - bad-distribution-in-changes-file: lintian on Ubuntu knows only Ubuntu releases,
+#   and the changelog says unstable.
 suppress=initial-upload-closes-no-bugs,no-homepage-field,debian-watch-file-is-missing
-[ "$dist" != noble ] || suppress=$suppress,spelling-error-in-binary
+suppress=$suppress,spelling-error-in-binary,bad-distribution-in-changes-file
 
-out=target/deb/$dist
+out=target/deb/out
 rm -rf "$out"
 mkdir -p "$out"
 for file in "$base.orig.tar.xz" "$base.orig-vendor.tar.xz" "$base.orig-sherpaonnx.tar.bz2"; do
@@ -102,22 +95,6 @@ tar -xf $BASE.orig.tar.xz -C $PKG --strip-components=1
 tar -xf $BASE.orig-vendor.tar.xz -C $PKG/vendor --strip-components=1
 tar -xf $BASE.orig-sherpaonnx.tar.bz2 -C $PKG/sherpaonnx --strip-components=1
 cp -r /src/debian $PKG/debian
-# The local entry is dated one second after the committed top entry, so the build
-# does not depend on when it runs (SOURCE_DATE_EPOCH comes from this date), and the
-# entry is newer than the one below it, as lintian wants.
-if [ -n "$SUFFIX" ]; then
-  (
-    cd $PKG
-    ts=$(($(dpkg-parsechangelog -S Timestamp) + 1))
-    date=$(LC_ALL=C date -u -R -d "@$ts")
-    DEBEMAIL=$(dpkg-parsechangelog -S Maintainer) dch --local "$SUFFIX" --distribution "$DIST" "Build for $DIST."
-    sed -i "0,/^ -- /s|^\( -- .*>  \).*|\1$date|" debian/changelog
-    v=$(dpkg-parsechangelog -S Version)
-    [ "$v" = "$UPSTREAM-$REVISION" ] || { echo "dch made version $v, not $UPSTREAM-$REVISION" >&2; exit 1; }
-    t=$(dpkg-parsechangelog -S Timestamp)
-    [ "$t" = "$ts" ] || { echo "the local changelog entry has timestamp $t, not $ts" >&2; exit 1; }
-  )
-fi
 (cd $PKG && dpkg-buildpackage -us -uc -S)
 dpkg-source -x ${BASE}-$REVISION.dsc build
 (cd build && dpkg-buildpackage -us -uc -b -Jauto)
@@ -142,7 +119,7 @@ fi
     -v "$root:/src:ro" -v "$root/$out:/out" \
     -e HOME=/tmp/home -e DEB_BUILD_OPTIONS \
     -e BASE="$base" -e PKG="koeinput-$upstream" -e UPSTREAM="$upstream" \
-    -e REVISION="${version##*-}${suffix:+${suffix}1}" -e SUFFIX="$suffix" -e DIST="$dist" \
+    -e REVISION="${version##*-}" \
     -e SUPPRESS="$suppress" \
     "$image" tini -g -- sh -c "$build" || echo $? >"$tmp/failed"
 } 2>&1 | tee "$out/build.log"
diff --git a/scripts/test-deb b/scripts/test-deb
index cc3baa7..eac9d3b 100755
--- a/scripts/test-deb
+++ b/scripts/test-deb
@@ -1,12 +1,10 @@
 #!/bin/sh
-# Installs the packages from target/deb/<dist>/ in a fresh container of the
-# distribution (debian:<dist>, ubuntu:24.04 for noble, ubuntu:26.04 for resolute)
+# Installs the packages from target/deb/out/ in a fresh container of one system
+# (Debian 13, testing or unstable, Ubuntu 24.04 for noble or 26.04 for resolute)
 # and runs the install test of scripts/lib/install-checks.sh: the installed files,
 # the koeinput command and man page, D-Bus activation of the daemon, loading the
 # addon in a headless fcitx5, then removal and a second install. apt needs the
-# network for the dependencies. The output also goes to target/deb/<dist>/test.log.
-# sid has no build of its own: "sid" tests the forky packages in debian:sid and
-# saves the output in target/deb/forky/test-sid.log.
+# network for the dependencies. The output also goes to target/deb/out/test-<name>.log.
 # Usage: scripts/test-deb trixie|forky|sid|noble|resolute
 set -eu
 root=$(cd "$(dirname "$0")/.." && pwd)
@@ -16,27 +14,21 @@ die() {
   echo "scripts/test-deb: $*" >&2
   exit 1
 }
-case "${1:-}" in
-  trixie) dist=$1 image=docker.io/library/debian:$1 suffix="~${1}1" log=test.log ;;
-  forky) dist=$1 image=docker.io/library/debian:$1 suffix='' log=test.log ;;
-  sid) dist=forky image=docker.io/library/debian:sid suffix='' log=test-sid.log ;;
-  noble) dist=$1 image=docker.io/library/ubuntu:24.04 suffix="~${1}1" log=test.log ;;
-  resolute) dist=$1 image=docker.io/library/ubuntu:26.04 suffix="~${1}1" log=test.log ;;
-  *)
-    echo "usage: scripts/test-deb trixie|forky|sid|noble|resolute" >&2
-    exit 2 ;;
-esac
+. scripts/lib/deb-images.sh
+image=$(deb_image "${1:-}") || {
+  echo "usage: scripts/test-deb trixie|forky|sid|noble|resolute" >&2
+  exit 2
+}
+log=test-$1.log
 
 version=$(sed -n '1s/^[^ ]* (\([^)]*\)).*/\1/p' debian/changelog)
 [ -n "$version" ] || die "cannot read the version from debian/changelog"
 version=${version#*:}
 upstream=${version%-*}
-# scripts/build-deb adds this local version to the trixie and Ubuntu builds.
-version=$version$suffix
-out=target/deb/$dist
+out=target/deb/out
 for pkg in koeinput fcitx5-koeinput; do
   [ -e "$out/${pkg}_${version}_amd64.deb" ] ||
-    die "$out/${pkg}_${version}_amd64.deb is missing; run scripts/build-deb $dist first"
+    die "$out/${pkg}_${version}_amd64.deb is missing; run scripts/build-deb first"
 done
 
 tmp=$(mktemp -d)
````

- [ ] **Step 4: Check the arguments**

Run: `scripts/build-deb x; echo $?; scripts/test-deb foo; echo $?`
Expected: a usage line and `2`, twice.

- [ ] **Step 5: Commit** (the build takes the files outside `debian/` from HEAD)

```sh
git add -A scripts packaging debian
git commit -m "Build one Debian package set for all Debian and Ubuntu systems"
```

- [ ] **Step 6: Build and test**

Build in a clone, so that the old tarballs in `target/deb/` stay untouched. Then run the five tests in parallel:

```sh
scripts/build-deb
for d in trixie forky sid noble resolute; do scripts/test-deb $d >/dev/null 2>&1 & done; wait
grep -c '^PASSED: all checks' target/deb/out/test-*.log
```

Expected: `target/deb/out/lintian.txt` has no `E:` or `W:` line, and every log counts 1.

### Task 2: Signed index, and the README commands as its test

**Files:**
- Create: `scripts/make-apt-index`, `scripts/test-apt`, `scripts/test-make-apt-index`
- Modify: `README.md` (section "Debian and Ubuntu")

**Interfaces:**
- Consumes: `deb_image` from Task 1.
- Produces: `scripts/make-apt-index FOLDER [PUBLIC_KEY]` with `APT_SIGNING_KEY` in the environment adds `Packages`, `InRelease` and `koeinput.asc` to FOLDER; `scripts/test-apt NAME [FOLDER]` prints `PASSED: koeinput <version> from apt`.

- [ ] **Step 1: Write the test**

`scripts/test-make-apt-index` (executable):

````sh
#!/bin/sh
# Tests scripts/make-apt-index and scripts/test-apt with throwaway keys and small
# stand-in packages: the good case, a changed index, and the inputs that must stop it.
# Usage: scripts/test-make-apt-index
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' HUP INT TERM

cat >"$tmp/run.sh" <<'EOF'
set -eu
apt-get update -qq
apt-get install -y -qq --no-install-recommends apt-utils gpg gpgv gpg-agent gpgconf >/dev/null 2>&1
cd /work
fail() { echo "FAIL: $*" >&2; exit 1; }

# key NAME: writes NAME.asc (public) and NAME.sec (secret)
key() {
  GNUPGHOME=$(mktemp -d)
  export GNUPGHOME
  gpg --batch --quiet --passphrase '' --quick-generate-key "$1" rsa4096 sign never 2>/dev/null
  gpg --armor --export "$1" >"$1.asc"
  gpg --armor --export-secret-keys "$1" >"$1.sec"
  gpgconf --kill all
  unset GNUPGHOME
}
# deb FOLDER PACKAGE VERSION ARCH
deb() {
  d=$(mktemp -d)
  mkdir -p "$d/DEBIAN" "$d/usr/bin" "$1"
  chmod 755 "$d"
  printf 'Package: %s\nVersion: %s\nArchitecture: %s\nMaintainer: Test <test@example.invalid>\nDescription: test\n' \
    "$2" "$3" "$4" >"$d/DEBIAN/control"
  printf '#!/bin/sh\necho "%s stand-in"\n' "$2" >"$d/usr/bin/$2"
  chmod 755 "$d/usr/bin/$2"
  dpkg-deb --root-owner-group -b "$d" "$1/$2_$3_$4.deb" >/dev/null
}
index() { APT_SIGNING_KEY=$(cat "$1") /src/scripts/make-apt-index "$2" right.asc >log 2>&1; }
refuses() {
  if index "$2" "$3"; then fail "accepted $1"; fi
  grep -q "$4" log || { cat log >&2; fail "$1: another error than expected"; }
  [ ! -e "$3/InRelease" ] || fail "$1: InRelease is there"
  echo "ok: refuses $1"
}

key right
key wrong
for p in koeinput fcitx5-koeinput; do deb good $p 1.0-1 amd64; done
index right.sec good || { cat log >&2; fail "the good folder"; }
index right.sec good || { cat log >&2; fail "the good folder a second time"; }
[ "$(ls good | tr '\n' ' ')" = "InRelease Packages fcitx5-koeinput_1.0-1_amd64.deb koeinput.asc koeinput_1.0-1_amd64.deb " ] ||
  fail "unexpected files: $(ls good)"
for line in 'Origin: koeinput' 'Label: koeinput' 'Suite: stable' 'Architectures: amd64'; do
  grep -qx "$line" good/InRelease || fail "InRelease has no line '$line'"
done
echo "ok: index of the good folder"

for p in koeinput fcitx5-koeinput; do deb wrongkey $p 1.0-1 amd64; done
refuses "another key" wrong.sec wrongkey 'does not belong to'
: >empty.sec
refuses "an empty key" empty.sec wrongkey 'APT_SIGNING_KEY is empty'
deb one koeinput 1.0-1 amd64
refuses "a missing package" right.sec one 'expected 2 .deb files'
deb versions koeinput 1.0-1 amd64
deb versions fcitx5-koeinput 1.0-2 amd64
refuses "different versions" right.sec versions 'the versions differ'
deb arch koeinput 1.0-1 arm64
deb arch fcitx5-koeinput 1.0-1 amd64
refuses "another architecture" right.sec arch 'is not for amd64'

cp -r good changed
sed -i 's/^Description: test$/Description: evil/' changed/Packages
EOF
mkdir "$tmp/work"
# The system of the runner that signs the release.
nice -n 10 podman run --rm -v "$root:/src:ro" -v "$tmp/work:/work" -v "$tmp/run.sh:/run.sh:ro" \
  docker.io/library/ubuntu:24.04 sh /run.sh

"$root/scripts/test-apt" trixie "$tmp/work/good" >"$tmp/log" 2>&1 || {
  cat "$tmp/log" >&2
  echo "FAIL: apt did not install from the good folder" >&2
  exit 1
}
grep '^PASSED' "$tmp/log"
if "$root/scripts/test-apt" trixie "$tmp/work/changed" >"$tmp/log" 2>&1; then
  echo "FAIL: apt accepted a changed Packages file" >&2
  exit 1
fi
grep -qE 'Hash Sum mismatch|unexpected size' "$tmp/log" || {
  cat "$tmp/log" >&2
  echo "FAIL: apt refused the changed folder for another reason than its hash" >&2
  exit 1
}
echo "ok: apt refuses a changed Packages file"
echo "PASSED: all checks"
````

- [ ] **Step 2: Run it to see it fail**

Run: `scripts/test-make-apt-index`
Expected: FAIL at "the good folder", because `scripts/make-apt-index` does not exist.

- [ ] **Step 3: Write the index script**

`scripts/make-apt-index` (executable):

````sh
#!/bin/sh
# Makes a folder with the two .deb files into the apt repository that a GitHub
# release serves: adds Packages, InRelease and the public key koeinput.asc.
# The secret key comes from the environment variable APT_SIGNING_KEY (armored text).
# Needs apt-ftparchive (apt-utils), dpkg-deb, gpg and gpgv.
# Usage: scripts/make-apt-index FOLDER [PUBLIC_KEY]   (default: packaging/apt/koeinput.asc)
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)

die() {
  echo "scripts/make-apt-index: $*" >&2
  exit 1
}
[ $# -eq 1 ] || [ $# -eq 2 ] || {
  echo "usage: scripts/make-apt-index FOLDER [PUBLIC_KEY]" >&2
  exit 2
}
public=$(realpath -- "${2:-$root/packaging/apt/koeinput.asc}")
[ -n "${APT_SIGNING_KEY:-}" ] || die "APT_SIGNING_KEY is empty"
cd "$1"

set -- *.deb
[ $# -eq 2 ] || die "expected 2 .deb files, found: $*"
[ "$(dpkg-deb -f "$1" Package) $(dpkg-deb -f "$2" Package)" = "fcitx5-koeinput koeinput" ] ||
  die "expected fcitx5-koeinput and koeinput, found: $*"
for deb in "$@"; do
  [ "$(dpkg-deb -f "$deb" Architecture)" = amd64 ] || die "$deb is not for amd64"
done
[ "$(dpkg-deb -f "$1" Version)" = "$(dpkg-deb -f "$2" Version)" ] || die "the versions differ: $*"

GNUPGHOME=$(mktemp -d)
export GNUPGHOME
trap 'gpgconf --kill all; rm -rf "$GNUPGHOME"' EXIT
trap 'exit 1' HUP INT TERM
printf '%s\n' "$APT_SIGNING_KEY" | gpg --batch --quiet --import

rm -f Packages Release InRelease koeinput.asc
apt-ftparchive packages . >"$GNUPGHOME/Packages"
mv "$GNUPGHOME/Packages" Packages
# Not written into the folder, because apt-ftparchive lists the index files it finds there.
# apt asks users to confirm a change of Origin, Label or Suite, so these stay as they are.
apt-ftparchive -o APT::FTPArchive::Release::Origin=koeinput \
  -o APT::FTPArchive::Release::Label=koeinput \
  -o APT::FTPArchive::Release::Suite=stable \
  -o APT::FTPArchive::Release::Architectures=amd64 \
  release . >"$GNUPGHOME/Release"
gpg --batch --digest-algo SHA512 --clearsign --output InRelease "$GNUPGHOME/Release"

# Users have the public key. An index signed with any other key must not get out.
gpg --batch --dearmor --output "$GNUPGHOME/public.gpg" "$public"
gpgv --keyring "$GNUPGHOME/public.gpg" InRelease || {
  rm -f InRelease
  die "APT_SIGNING_KEY does not belong to $public"
}
install -m 644 "$public" koeinput.asc
chmod 644 Packages InRelease
````

- [ ] **Step 4: Put the apt line into the README**

`scripts/test-apt` runs the first `sh` block of this section.

````diff
diff --git a/README.md b/README.md
index 6b3f139..b77499c 100644
--- a/README.md
+++ b/README.md
@@ -23,24 +23,26 @@ KoeInput has two packages:
 - `fcitx5-koeinput`: the fcitx5 addon. It needs `koeinput` of the same version.
 
 Packages are built for Debian 13 (trixie), Debian testing (forky) and unstable (sid), Ubuntu 24.04, Ubuntu 26.04, Fedora 44 and Arch Linux.
-Build them from a source checkout as described in [docs/development.md](docs/development.md#packages); the file names below are what the build produces.
+The package files are in the [releases](https://github.com/sugi/koeinput/releases). To build them from a source checkout, see [docs/development.md](docs/development.md#packages).
 
 ### Debian and Ubuntu
 
+Add the apt repository. The commands are the same for Debian 13, testing (forky) and unstable (sid), and for Ubuntu 24.04 and 26.04. `sudo apt update && sudo apt upgrade` then also updates KoeInput:
+
 ```sh
-sudo apt install ./koeinput_0.1.0-1~trixie1_amd64.deb ./fcitx5-koeinput_0.1.0-1~trixie1_amd64.deb
+sudo apt update && sudo apt install ca-certificates curl &&
+sudo curl -fsSL -o /usr/share/keyrings/koeinput.asc \
+  https://github.com/sugi/koeinput/releases/latest/download/koeinput.asc &&
+echo 'deb [signed-by=/usr/share/keyrings/koeinput.asc] https://github.com/sugi/koeinput/releases/latest/download ./' |
+  sudo tee /etc/apt/sources.list.d/koeinput.list &&
+sudo apt update && sudo apt install koeinput fcitx5-koeinput
 ```
 
-This example is for Debian 13. Install the packages built for your release; the version in the file name tells which one it is:
-
-| Release | `koeinput` package |
-|---|---|
-| Debian 13 (trixie) | `koeinput_0.1.0-1~trixie1_amd64.deb` |
-| Debian testing (forky) and unstable (sid) | `koeinput_0.1.0-1_amd64.deb` |
-| Ubuntu 24.04 | `koeinput_0.1.0-1~noble1_amd64.deb` |
-| Ubuntu 26.04 | `koeinput_0.1.0-1~resolute1_amd64.deb` |
+Or download the two `.deb` files from the [releases](https://github.com/sugi/koeinput/releases). Installed this way, they get no updates:
 
-Packages built for a newer release do not install on an older one: apt reports unmet dependencies such as `libc6 (>= 2.43)`.
+```sh
+sudo apt install ./koeinput_0.1.0-1_amd64.deb ./fcitx5-koeinput_0.1.0-1_amd64.deb
+```
 
 ### Fedora
 
````

- [ ] **Step 5: Write the apt test**

`scripts/test-apt` (executable):

````sh
#!/bin/sh
# Runs the apt commands of README.md in a fresh container and checks what they
# installed. Without FOLDER they use the published release on GitHub; with FOLDER,
# a folder that scripts/make-apt-index made takes its place.
# Usage: scripts/test-apt trixie|forky|sid|noble|resolute [FOLDER]
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
. "$root/scripts/lib/deb-images.sh"
url=https://github.com/sugi/koeinput/releases/latest/download

usage() {
  echo "usage: scripts/test-apt trixie|forky|sid|noble|resolute [FOLDER]" >&2
  exit 2
}
[ $# -eq 1 ] || [ $# -eq 2 ] || usage
image=$(deb_image "$1") || usage

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' HUP INT TERM
# The first sh block of the section, which is what users copy.
awk '/^### /{s = ($0 == "### Debian and Ubuntu")} s && /^```$/ && b {exit} s && b {print} s && /^```sh$/ {b = 1}' \
  "$root/README.md" >"$tmp/readme.sh"
grep -qF "$url ./" "$tmp/readme.sh" || {
  echo "scripts/test-apt: no apt line with $url in README.md" >&2
  exit 1
}
if [ $# -eq 2 ]; then
  sed -i "s|$url|file:///repo|g" "$tmp/readme.sh"
  set -- "$1" -v "$(realpath -- "$2"):/repo:ro"
fi
shift

cat >"$tmp/run.sh" <<'EOF'
set -eu
export DEBIAN_FRONTEND=noninteractive
echo 'APT::Get::Assume-Yes "true";' >/etc/apt/apt.conf.d/99test
printf '#!/bin/sh\nexec "$@"\n' >/usr/local/bin/sudo
chmod +x /usr/local/bin/sudo
sh -eu /test/readme.sh
dpkg-query -W koeinput fcitx5-koeinput
apt-cache policy koeinput
installed=$(dpkg-query -W -f '${Version}' koeinput)
[ "$(dpkg-query -W -f '${Version}' fcitx5-koeinput)" = "$installed" ]
apt-get update -q
apt-cache policy koeinput | grep -qx "  Candidate: $installed"
koeinput --version
echo "PASSED: koeinput $installed from apt"
EOF
nice -n 10 podman run --rm -v "$tmp:/test:ro" "$@" "$image" sh /test/run.sh
````

- [ ] **Step 6: Run the test**

Run: `scripts/test-make-apt-index`
Expected: seven `ok:` lines, `PASSED: koeinput 1.0-1 from apt` and `PASSED: all checks`, in about a minute.

- [ ] **Step 7: Run it with the real packages**

Sign a copy of the packages from Task 1 with a throwaway key in a container, then run `scripts/test-apt NAME FOLDER` for the five systems in parallel.
Expected: `PASSED: koeinput 0.1.0-1 from apt` five times.

- [ ] **Step 8: Commit**

```sh
git add scripts README.md
git commit -m "Add the signed apt index and its tests"
```

### Task 3: Workflows

**Files:**
- Create: `.github/workflows/apt-check.yml`
- Modify: `.github/workflows/release.yml`, `.github/workflows/ci.yml`

**Interfaces:**
- Consumes: the scripts of Tasks 1 and 2; the environment `release` with the secret `APT_SIGNING_KEY`, which exists.

- [ ] **Step 1: Change the workflows**

`.github/workflows/apt-check.yml`:

````
# Installs the published release with the apt commands of the README on every
# supported Debian and Ubuntu system. The weekly run finds changes in Debian
# testing and unstable that break the packages between two releases.
name: apt check

on:
  release:
    types: [published]
  schedule:
    - cron: '17 3 * * 1'
  workflow_dispatch:

permissions:
  contents: read

jobs:
  published:
    name: Look for a published release
    runs-on: ubuntu-24.04
    timeout-minutes: 5
    outputs:
      found: ${{ steps.find.outputs.found }}
    steps:
      - id: find
        env:
          GH_TOKEN: ${{ github.token }}
          GH_REPO: ${{ github.repository }}
          PUBLISHED: ${{ github.event.release.tag_name }}
        run: |
          set -euo pipefail
          # apt reads the release that GitHub marks as latest, never a pre-release.
          if [ -n "$PUBLISHED" ]; then
            latest=$(gh api "repos/$GH_REPO/releases/latest" --jq .tag_name) || latest=none
            if [ "$latest" != "$PUBLISHED" ]; then
              echo "::error::$PUBLISHED was published, but the latest release is $latest, so apt users do not get it."
              exit 1
            fi
          fi
          count=$(gh release list --exclude-drafts --exclude-pre-releases --limit 1 --json tagName --jq length)
          if [ "$count" -gt 0 ]; then
            echo "found=true" >>"$GITHUB_OUTPUT"
          else
            echo "::notice::There is no published release yet."
          fi

  install:
    name: apt install (${{ matrix.dist }})
    needs: published
    if: needs.published.outputs.found == 'true'
    runs-on: ubuntu-24.04
    timeout-minutes: 20
    strategy:
      fail-fast: false
      matrix:
        dist: [trixie, forky, sid, noble, resolute]
    steps:
      - uses: actions/checkout@v7
        with:
          persist-credentials: false
      - uses: ./.github/actions/podman-mirror
      - run: scripts/test-apt ${{ matrix.dist }}
````

````diff
diff --git a/.github/workflows/ci.yml b/.github/workflows/ci.yml
index 3f5be4d..f4c6ce3 100644
--- a/.github/workflows/ci.yml
+++ b/.github/workflows/ci.yml
@@ -158,3 +158,14 @@ jobs:
         env:
           KOEINPUT_DEV_IMAGE: bookworm
         run: scripts/addon test
+
+  apt-index:
+    name: apt index
+    runs-on: ubuntu-24.04
+    timeout-minutes: 15
+    steps:
+      - uses: actions/checkout@v7
+        with:
+          persist-credentials: false
+      - uses: ./.github/actions/podman-mirror
+      - run: scripts/test-make-apt-index
diff --git a/.github/workflows/release.yml b/.github/workflows/release.yml
index 123044c..0a83062 100644
--- a/.github/workflows/release.yml
+++ b/.github/workflows/release.yml
@@ -71,27 +71,10 @@ jobs:
       fail-fast: false
       matrix:
         include:
-          - target: trixie
-            build: scripts/build-deb trixie
-            test: scripts/test-deb trixie
-            logs: target/deb/trixie/test.log
-            packages: target/deb/trixie/koeinput_*_amd64.deb target/deb/trixie/fcitx5-koeinput_*_amd64.deb
-          # The forky packages are also the packages for sid.
-          - target: forky
-            build: scripts/build-deb forky
-            test: scripts/test-deb forky && scripts/test-deb sid
-            logs: target/deb/forky/test.log target/deb/forky/test-sid.log
-            packages: target/deb/forky/koeinput_*_amd64.deb target/deb/forky/fcitx5-koeinput_*_amd64.deb
-          - target: noble
-            build: scripts/build-deb noble
-            test: scripts/test-deb noble
-            logs: target/deb/noble/test.log
-            packages: target/deb/noble/koeinput_*_amd64.deb target/deb/noble/fcitx5-koeinput_*_amd64.deb
-          - target: resolute
-            build: scripts/build-deb resolute
-            test: scripts/test-deb resolute
-            logs: target/deb/resolute/test.log
-            packages: target/deb/resolute/koeinput_*_amd64.deb target/deb/resolute/fcitx5-koeinput_*_amd64.deb
+          # One build for all Debian and Ubuntu systems; the job deb-install tests it.
+          - target: deb
+            build: scripts/build-deb
+            packages: target/deb/out/koeinput_*_amd64.deb target/deb/out/fcitx5-koeinput_*_amd64.deb
           - target: fedora44
             build: scripts/build-rpm fedora44
             test: scripts/test-rpm fedora44
@@ -128,10 +111,12 @@ jobs:
       - name: Build
         run: ${{ matrix.build }}
       - name: Install test
+        if: matrix.test
         run: ${{ matrix.test }}
       # The install test passes with a warning when fcitx5 cannot run without a
       # display, and the addon load is then not checked. A release needs every check.
       - name: The install test ran every check
+        if: matrix.test
         env:
           LOGS: ${{ matrix.logs }}
         run: |
@@ -173,16 +158,45 @@ jobs:
           df -h /
           podman system df || true
 
+  deb-install:
+    name: Install test (${{ matrix.dist }})
+    needs: packages
+    runs-on: ubuntu-24.04
+    timeout-minutes: 30
+    strategy:
+      fail-fast: false
+      matrix:
+        dist: [trixie, forky, sid, noble, resolute]
+    steps:
+      - uses: actions/checkout@v7
+        with:
+          persist-credentials: false
+      - uses: ./.github/actions/podman-mirror
+      - uses: actions/download-artifact@v8
+        with:
+          name: packages-deb
+          path: target/deb/out
+      - run: scripts/test-deb ${{ matrix.dist }}
+      # The test passes with a warning when it could not check the addon load.
+      - run: |
+          grep -qx 'PASSED: all checks' target/deb/out/test-${{ matrix.dist }}.log
+
   release:
     name: Draft release
-    needs: [sources, packages]
+    needs: [sources, packages, deb-install]
     # Not on a manual dispatch, even from a tag: that run only uploads artifacts.
     if: github.event_name == 'push' && startsWith(github.ref, 'refs/tags/v')
     runs-on: ubuntu-24.04
     timeout-minutes: 15
+    # Holds the key that signs the apt index, and gives it only to v* tags.
+    environment: release
     permissions:
       contents: write
     steps:
+      - uses: actions/checkout@v7
+        with:
+          persist-credentials: false
+      - uses: ./.github/actions/podman-mirror
       - uses: actions/download-artifact@v8
         with:
           path: dist
@@ -209,6 +223,20 @@ jobs:
           (cd "$out" && sha256sum -- * >"$RUNNER_TEMP/SHA256SUMS")
           mv "$RUNNER_TEMP/SHA256SUMS" "$out/"
           cat "$out/SHA256SUMS"
+      - name: Tools for the apt index
+        run: command -v apt-ftparchive || { sudo apt-get update && sudo apt-get install -y apt-utils; }
+      - name: Sign the apt index
+        env:
+          APT_SIGNING_KEY: ${{ secrets.APT_SIGNING_KEY }}
+        run: |
+          set -euo pipefail
+          mkdir "$RUNNER_TEMP/apt"
+          cp dist/packages-deb/*.deb "$RUNNER_TEMP/apt/"
+          scripts/make-apt-index "$RUNNER_TEMP/apt"
+      - name: Install from the index with the commands of the README
+        run: scripts/test-apt trixie "$RUNNER_TEMP/apt"
+      - name: Add the index to the release files
+        run: cp "$RUNNER_TEMP"/apt/{Packages,InRelease,koeinput.asc} "$RUNNER_TEMP/release/"
       - name: Create the draft release
         env:
           GH_TOKEN: ${{ github.token }}
````

- [ ] **Step 2: Check them**

Parse the three files as YAML, and run actionlint in a container (`docker.io/rhysd/actionlint`). Then run the script of the step `find` by hand with a stand-in `gh`:

| `PUBLISHED` | latest release | Expected |
|---|---|---|
| empty | none | exit 0, no `found=true` |
| empty | `v0.1.0` | exit 0, `found=true` |
| `v0.1.0` | `v0.1.0` | exit 0, `found=true` |
| `v0.1.0` | none (404) | exit 1 |
| `v0.2.0` | `v0.1.0` | exit 1 |

- [ ] **Step 3: Commit**

```sh
git add .github
git commit -m "Sign the apt index in the release workflow and check it after publishing"
```

### Task 4: Documentation

**Files:**
- Modify: `README.ja.md`, `docs/release.md`, `docs/development.md`, `docs/decisions.md`, `docs/status.md`, `docs/followups.md`

- [ ] **Step 1: `README.ja.md`**: the same section as in `README.md`, with the same commands, and this text: 「apt リポジトリを登録します。コマンドは Debian 13、testing (forky)、unstable (sid)、Ubuntu 24.04、26.04 で共通です。以後は `sudo apt update && sudo apt upgrade` で KoeInput も更新されます。」 and 「[リリース](https://github.com/sugi/koeinput/releases)から 2 つの `.deb` をダウンロードして入れることもできます。この場合は自動では更新されません。」 In the paragraph above the section, replace the second line with 「パッケージのファイルは[リリース](https://github.com/sugi/koeinput/releases)にあります。ソースからのビルド方法は [docs/development.md](docs/development.md#packages) にあります（英語）。」
- [ ] **Step 2: `docs/release.md`**
  - New section "The apt repository": the URL; the key (RSA 4096, no expiry, fingerprint `F9772E6529D19DD4C30816FA05F6C39581874ABC`), its two places (environment `release`, 1Password) and the rule `v*` tags only; the values that must not change; what to do when the key leaks (spec, section 5).
  - "Before you tag": `scripts/build-deb && scripts/test-deb trixie`.
  - "What CI does": three package targets, the job `deb-install`, the signing steps, `apt-check.yml`.
  - "After the build": 6 packages, three orig tarballs, `SHA256SUMS`, `Packages`, `InRelease`, `koeinput.asc`; do not publish without the last three. Publish it as the latest release, not as a pre-release: apt users get only the latest one. After publishing, check the run of `apt-check.yml`. When a weekly run fails on forky or sid, decide whether to drop that system or to build one index per system (spec, section 1).
  - The last line says that signing packages is not part of the process: change it to RPM and Arch packages.
- [ ] **Step 3: `docs/development.md`**: the table in "Packages", "Debian packages" (one build on Ubuntu 24.04 and why, no version suffix, the suppressed lintian tags, `scripts/make-apt-index`, `scripts/test-apt`, `scripts/test-make-apt-index`), "New sherpa-onnx pin" (drop the step about lintian overrides), "Install on the host" (paths `target/deb/out/`), "CI" (the new job and workflow).
- [ ] **Step 4: `docs/decisions.md`**: the decision of 2026-12-25 with its reason; mark the entry of 2026-10-22 about trixie and forky builds, and the one about Rust from trixie-backports, as replaced. Add to the hosting entry that the repository is public.
- [ ] **Step 5: `docs/status.md`, `docs/followups.md`**: the current state, the public repository, the new paths; drop the follow-ups about sid after the forky release and about `~` in file names, which no longer apply.
- [ ] **Step 6: Check**

Run: `grep -rnE 'build-deb (trixie|forky|noble|resolute)|target/deb/(trixie|forky|noble|resolute)|~(trixie|noble|resolute)1|lintian-overrides|deb-(<dist>|trixie|forky|noble|resolute)|target/deb/<dist>|build-deb <dist>|packages-(trixie|forky|noble|resolute)|for each distribution' README* docs/*.md scripts packaging debian .github`
Expected: only the history in `docs/decisions.md`. Compare the `sh` blocks of the two READMEs: they are the same.

- [ ] **Step 7: Commit**

```sh
git add README.ja.md docs
git commit -m "Document the apt repository and the single Debian build"
```

### Task 5: Final check

- [ ] Run in parallel: `scripts/test-make-apt-index`, `scripts/gen-copyright --check`, `sh -n` on the changed scripts. The Rust and addon code does not change.
- [ ] One review of the whole branch by a fresh reviewer; fix what is right.
- [ ] Report to the user, who decides about merge and push. After the push, a manual run of `release.yml` tests everything except the signing job, which needs a tag.
