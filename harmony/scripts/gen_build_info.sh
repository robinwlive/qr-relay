#!/bin/sh
# 生成构建时间戳，供设置页展示。
set -e
cd "$(dirname "$0")/.."
OUT=entry/src/main/ets/core/BuildInfo.ets
NOW=$(date '+%Y-%m-%d %H:%M')
cat > "$OUT" <<EOT
/** 构建信息：由 harmony/scripts/gen_build_info.sh 在构建前重写。 */
export const BUILD_TIME: string = '$NOW';
EOT
echo "BuildInfo: $NOW"
