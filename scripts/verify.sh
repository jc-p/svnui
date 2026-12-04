#!/usr/bin/env bash
# 本地与 CI 共用的离线验证入口；默认仅检查安装/发布脚本。
set -euo pipefail
cd "$(dirname "$0")/.."

usage() {
  echo '用法: bash scripts/verify.sh [scripts|unit|svn|features|all]'
  echo '默认 scripts；all 会运行全部测试和功能边界检查。'
  echo '依赖需提前准备；此脚本不安装工具、不下载依赖、不发布。'
}

MODE="${1:-scripts}"
[ "$#" -le 1 ] || { usage >&2; exit 2; }
case "$MODE" in
  scripts|unit|svn|features|all) ;;
  -h|--help) usage; exit 0 ;;
  *) usage >&2; exit 2 ;;
esac

require() {
  command -v "$1" >/dev/null || { echo "缺少命令: $1" >&2; exit 1; }
}

# 测试不得依赖维护者的配置或缓存；不修改 HOME 和已有用户文件。
SANDBOX="$(mktemp -d "${TMPDIR:-/tmp}/svnui-verify.XXXXXX")"
trap 'rm -rf -- "$SANDBOX"' EXIT
export SVNUI_CONFIG="$SANDBOX/config.toml"
export XDG_CACHE_HOME="$SANDBOX/cache"
: > "$SVNUI_CONFIG"

verify_scripts() {
  require python3
  bash -n install.sh install-local.sh scripts/install-local.sh \
    scripts/verify.sh scripts/dist.sh scripts/release.sh scripts/bump.sh
  python3 -B -m unittest discover -s tests -p release_scripts.py
  python3 -B -m unittest discover -s tests -p install_script.py
  if [ "$(uname -s)" = Darwin ]; then
    require ruby
    ruby -c Formula/svnui.rb
  fi
}

verify_unit() {
  require cargo
  cargo test --offline --locked
}

verify_svn() {
  require cargo
  require svn
  require svnadmin
  cargo test --offline --locked -- --ignored
}

verify_features() {
  require cargo
  cargo check --offline --locked --no-default-features --all-targets
  cargo check --offline --locked --no-default-features --features tui --all-targets
}

if [ "$MODE" = all ]; then
  verify_scripts
  verify_unit
  verify_svn
  verify_features
else
  "verify_$MODE"
fi
