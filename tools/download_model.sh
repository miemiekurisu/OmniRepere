#!/usr/bin/env bash
# Model-artifact fetcher (tools/, AGENTS §40/§41): every download lands in
# _tmp/downloads/<name>/ for reproducible runs; nothing enters the repo.
# Shas are printed for MODEL_BOM.json capture, NOT trusted blindly — a
# mismatched host can always serve new bytes, so pinning happens via the
# MODEL_BOM review flow, not this script.
set -euo pipefail

usage() {
    cat <<'USE'
usage: download_model.sh <target-name> (<url> (<file>))* ; fetches each
<url> into _tmp/downloads/<target-name>/<file|basename>; prints sha256.
examples:
  download_model.sh bge-small-zh-v1.5 \
    https://huggingface.co/Xenova/bge-small-zh-v1.5/resolve/main/onnx/model_quantized.onnx onnx_model_quantized.onnx \
    https://huggingface.co/Xenova/bge-small-zh-v1.5/resolve/main/tokenizer.json tokenizer.json
USE
    exit 2
}

[ $# -lt 3 ] && usage
name=$1; shift
root=_tmp/downloads/$name
mkdir -p "$root"

while [ $# -ge 2 ]; do
    url=$1; fname=$2; shift 2
    [ "$fname" != "-" ] || fname="${url##*/}"
    dest="$root/$fname"
    echo "== $name/$fname <- $url"
    if [ -s "$dest" ]; then
        echo "   cached: $dest"
    else
        curl -fsSL --retry 3 --retry-delay 2 -o "$dest.part" "$url"
        mv "$dest.part" "$dest"
    fi
    echo "   sha256: $(sha256sum "$dest" | awk '{print $1}')  size=$(du -h "$dest" | awk '{print $1}')"
done
echo "done: $root"
