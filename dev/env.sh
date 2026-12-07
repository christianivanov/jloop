# Source this file (`. dev/env.sh`) to use the development JDK and Maven in the current shell.
# Run dev/setup-tools.sh first.
TOOLS="${JLOOP_DEV_TOOLS:-$HOME/.local/share/jloop-dev}"
if [ -d "$TOOLS/jdk-21.0.13.1+2/Contents/Home" ]; then
  JAVA_HOME="$TOOLS/jdk-21.0.13.1+2/Contents/Home"
else
  JAVA_HOME="$TOOLS/jdk-21.0.13.1+2"
fi
export JAVA_HOME
export PATH="$JAVA_HOME/bin:$TOOLS/apache-maven-3.9.16/bin:$PATH"
unset TOOLS
