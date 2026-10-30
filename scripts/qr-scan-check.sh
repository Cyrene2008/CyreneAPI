#!/usr/bin/env bash
# 二维码可扫性回归：SVG → PNG（rsvg-convert）→ zbarimg 解码，逐条对拍原文。
#
# 用法：
#   scripts/qr-scan-check.sh                      # 本地 http://127.0.0.1:9094
#   scripts/qr-scan-check.sh https://api.cyrene.hk
#
# ⚠️ 线上验收不要直接跑这个脚本：家机构建产物不等于用户实际拿到的响应。
# 线上流程是「云机生成 → scp 回家机复核」，用 scripts/qr-scan-cloud.sh：
# 它在云机上对着**已部署**的二进制取 SVG、就地栅格化成 PNG；把 PNG 拷回家机后
# 再用本脚本同款命令扫一遍（zbarimg --quiet --raw <dir>/*.png），两处结论一致才算数。
# 本脚本留作渲染器差异参考与本地开发自测。
set -u
BASE="${1:-http://127.0.0.1:9094}"
DIR="$(mktemp -d)"
trap 'rm -rf "$DIR"' EXIT

URL='https://api.cyrene.hk/v1/almanac?date=2026-10-30&tz=Asia%2FShanghai&ref=nightly-scan-check&payload=0123456789abcdefghijklmnopqrstuvwxyz'
TEXTS=("hello" "南岸区长生桥镇" "$URL")
SIZES=(512 1024)  # size 只允许 512–2048
FAIL=0

for theme in default cyrene; do
  for size in "${SIZES[@]}"; do
    for text in "${TEXTS[@]}"; do
      svg="$DIR/qr.svg"
      png="$DIR/qr.png"
      rm -f "$svg" "$png"
      code="$(curl -s -f -G -o "$svg" -w '%{http_code}' "$BASE/v1/image/qrcode" \
        --data-urlencode "text=$text" \
        --data-urlencode "size=$size" \
        --data-urlencode "theme=$theme")" || code=000
      label="theme=$theme size=$size text=${text:0:18}"
      if [ "$code" != "200" ] || [ ! -s "$svg" ] || ! grep -q 'viewBox' "$svg"; then
        printf 'FAIL %s（拿到 HTTP %s，SVG 不可用）\n' "$label" "$code"
        FAIL=$((FAIL + 1))
        continue
      fi
      rsvg-convert -w "$size" -h "$size" "$svg" -o "$png" 2>/dev/null
      decoded="$(zbarimg --quiet --raw "$png" 2>/dev/null)"
      if [ "$decoded" = "$text" ]; then
        printf 'ok   %s\n' "$label"
      else
        printf 'FAIL %s（扫码结果：%s）\n' "$label" "${decoded:0:40}"
        FAIL=$((FAIL + 1))
      fi
    done
  done
done

printf '\n第一轮（两种主题 × 两种尺寸 × 三段文本）结束，当前失败 %d 条\n' "$FAIL"

# 另外抽查几个渐变角度：换角度不能让二维码扫不出来。
for angle in 0 45 135 270 360; do
  svg="$DIR/angle.svg"
  png="$DIR/angle.png"
  rm -f "$svg" "$png"
  curl -s -f -G -o "$svg" "$BASE/v1/image/qrcode" \
    --data-urlencode "text=hello" --data-urlencode "size=512" \
    --data-urlencode "theme=cyrene" --data-urlencode "angle=$angle"
  rsvg-convert -w 512 -h 512 "$svg" -o "$png" 2>/dev/null
  decoded="$(zbarimg --quiet --raw "$png" 2>/dev/null)"
  if [ "$decoded" = "hello" ]; then
    printf 'ok   angle=%s size=512 text=hello\n' "$angle"
  else
    printf 'FAIL angle=%s size=512（扫码结果：%s）\n' "$angle" "${decoded:0:40}"
    FAIL=$((FAIL + 1))
  fi
done

printf '\n合计失败 %d 条\n' "$FAIL"
exit $([ "$FAIL" -eq 0 ] && echo 0 || echo 1)
