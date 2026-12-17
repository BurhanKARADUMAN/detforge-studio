#!/usr/bin/env bash
# Creates the WSL conda environment used by DetForge analysis scripts.
#   wsl -e bash /mnt/c/.../tools/setup_analysis_env.sh
# Installs Miniforge into ~/miniforge3 if missing, then creates/updates env `detforge`.
# Afterwards run `py tools/probe_env.py` on Windows so env_profile.json picks it up.
set -euo pipefail

PREFIX="${DETFORGE_CONDA_PREFIX:-$HOME/miniforge3}"
ENV_NAME="${DETFORGE_ENV_NAME:-detforge}"
PACKAGES=(python=3.12 numpy scipy pandas matplotlib pyarrow h5py openpyxl)

if [ ! -x "$PREFIX/bin/conda" ]; then
    arch="$(uname -m)"
    url="https://github.com/conda-forge/miniforge/releases/latest/download/Miniforge3-Linux-${arch}.sh"
    tmp="$(mktemp -d)"
    echo "Downloading Miniforge ($arch)..."
    curl -fsSL -o "$tmp/miniforge.sh" "$url"
    bash "$tmp/miniforge.sh" -b -p "$PREFIX"
    rm -rf "$tmp"
fi

if "$PREFIX/bin/conda" env list | awk '{print $1}' | grep -qx "$ENV_NAME"; then
    echo "Updating env $ENV_NAME..."
    "$PREFIX/bin/conda" install -y -n "$ENV_NAME" -c conda-forge "${PACKAGES[@]}"
else
    echo "Creating env $ENV_NAME..."
    "$PREFIX/bin/conda" create -y -n "$ENV_NAME" -c conda-forge "${PACKAGES[@]}"
fi

PY="$PREFIX/envs/$ENV_NAME/bin/python"
export PYTHONNOUSERSITE=1  # ~/.local packages must not shadow the env
"$PY" -c "import numpy, scipy, pandas, matplotlib, pyarrow, h5py, openpyxl; print('detforge env OK:', numpy.__version__, scipy.__version__, pandas.__version__)"
echo "python=$PY"
