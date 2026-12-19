#!/bin/sh
# Installs the newest RustingStrata release for Linux x86_64 or macOS arm64 into ~/.local/bin (or $RUSTINGSTRATA_DIR):
#   curl -fsSL https://raw.githubusercontent.com/llollin/RussianRustingStrata/main/install.sh | sh
# Later updates: rustingstrata update
set -eu

case "$(uname -s)-$(uname -m)" in
    Linux-x86_64) asset=rustingstrata-linux-x86_64 ;;
    Darwin-arm64) asset=rustingstrata-macos-arm64 ;;
    *) echo "Unsupported platform: $(uname -s) $(uname -m)" >&2; exit 1 ;;
esac
dir=${RUSTINGSTRATA_DIR:-$HOME/.local/bin}
url=https://github.com/llollin/RussianRustingStrata/releases/latest/download/$asset
mkdir -p "$dir"
echo "downloading $url"
if command -v curl >/dev/null; then
    curl -fL --progress-bar -o "$dir/rustingstrata.new" "$url"
else
    wget -q --show-progress -O "$dir/rustingstrata.new" "$url"
fi
chmod 755 "$dir/rustingstrata.new"
mv -f "$dir/rustingstrata.new" "$dir/rustingstrata"
echo "installed $("$dir/rustingstrata" --version) to $dir/rustingstrata"
case ":$PATH:" in
    *":$dir:"*) ;;
    *) echo "note: $dir is not in PATH; add it (for bash: echo 'export PATH=\"$dir:\$PATH\"' >> ~/.bashrc) or run $dir/rustingstrata" ;;
esac
echo
echo "Start:  rustingstrata serve --gpu --open   (chat page in the browser; it downloads models)"
echo "   or:  rustingstrata interface            (a few questions in the terminal)"
echo "Update: rustingstrata update"
