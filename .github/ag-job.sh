set -o pipefail; cargo xtask feature-matrix --set default --slow only 2>&1 | tail -60; echo "rc fmslow $?"
