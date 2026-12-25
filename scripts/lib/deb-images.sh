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
