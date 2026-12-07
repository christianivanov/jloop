#!/bin/sh
# Downloads the JDK and Maven used to develop jloop into a private folder.
# Nothing is installed system-wide and the machine's default JDK is untouched:
# use them through `. dev/env.sh`, which only sets JAVA_HOME and PATH for the current shell.
set -eu

TOOLS="${JLOOP_DEV_TOOLS:-$HOME/.local/share/jloop-dev}"

JDK_VERSION="21.0.13.1+2"
JDK_DIR="jdk-21.0.13.1+2"
MAVEN_VERSION="3.9.16"

case "$(uname -s)-$(uname -m)" in
  Darwin-x86_64) JDK_OS=mac; JDK_ARCH=x64 ;;
  Darwin-arm64) JDK_OS=mac; JDK_ARCH=aarch64 ;;
  Linux-x86_64) JDK_OS=linux; JDK_ARCH=x64 ;;
  Linux-aarch64) JDK_OS=linux; JDK_ARCH=aarch64 ;;
  *) echo "unsupported platform: $(uname -s)-$(uname -m)" >&2; exit 1 ;;
esac

mkdir -p "$TOOLS"
cd "$TOOLS"

sha256() { shasum -a 256 "$1" | cut -d' ' -f1; }
sha512() { shasum -a 512 "$1" | cut -d' ' -f1; }

if [ ! -d "$JDK_DIR" ]; then
  api="https://api.adoptium.net/v3/assets/release_name/eclipse/jdk-$(printf %s "$JDK_VERSION" | sed 's/+/%2B/')"
  meta=$(curl -fsSL "$api?architecture=$JDK_ARCH&image_type=jdk&os=$JDK_OS&jvm_impl=hotspot")
  link=$(printf %s "$meta" | python3 -c 'import json,sys; print(json.load(sys.stdin)["binaries"][0]["package"]["link"])')
  sum=$(printf %s "$meta" | python3 -c 'import json,sys; print(json.load(sys.stdin)["binaries"][0]["package"]["checksum"])')
  curl -fsSL -o jdk.tar.gz "$link"
  [ "$(sha256 jdk.tar.gz)" = "$sum" ] || { echo "JDK checksum mismatch" >&2; rm -f jdk.tar.gz; exit 1; }
  tar -xzf jdk.tar.gz
  rm jdk.tar.gz
fi

maven_dir="apache-maven-$MAVEN_VERSION"
if [ ! -d "$maven_dir" ]; then
  base="https://archive.apache.org/dist/maven/maven-3/$MAVEN_VERSION/binaries/$maven_dir-bin.tar.gz"
  curl -fsSL -o maven.tar.gz "$base"
  sum=$(curl -fsSL "$base.sha512" | cut -d' ' -f1)
  [ "$(sha512 maven.tar.gz)" = "$sum" ] || { echo "Maven checksum mismatch" >&2; rm -f maven.tar.gz; exit 1; }
  tar -xzf maven.tar.gz
  rm maven.tar.gz
fi

echo "Tools ready in $TOOLS"
