#!/usr/bin/env bash
# 二维码可扫性回归：公网/本地 SVG → PNG → zbarimg。
# 用法：bash scripts/qr-scan-check.sh [base-url]
set -u
BASE="${1:-http://127.0.0.1:9194}"
DIR="$(mktemp -d)"
trap 'rm -rf "$DIR"' EXIT

URL='https://api.cyrene.hk/v1/almanac?date=2026-10-30&tz=Asia%2FShanghai&ref=nightly-scan-check&payload=0123456789abcdefghijklmnopqrstuvwxyz'
TEXTS=("hello" "南岸区长生桥镇" "$URL")
SIZES=(128 256 512)
FAIL=0

for theme in default cyrene; do
  for size in "${SIZES[@]}"; do
    for text in "${TEXTS[@]}"; do
      svg="$DIR/qr.svg"
      png="$DIR/qr.png"
      curl -s -G "$BASE/v1/image/qrcode" \
        --data-urlencode "text=$text" \
        --data-urlencode "size=$size" \
        --data-urlencode "theme=$theme" -o "$svg"
      rsvg-convert -w "$size" -h "$size" "$svg" -o "$png" 2>/dev/null
      decoded="$(zbarimg --quiet --raw "$png" 2>/dev/null)"
      label="theme=$theme size=$size text=${text:0:18}"
      if [ "$decoded" = "$text" ]; then
        printf 'ok   %s\n' "$label"
      else
        printf 'FAIL %s（扫码结果：%s）\n' "$label" "${decoded:0:40}"
        FAIL=$((FAIL + 1))
      fi
    done
  done
done

printf '\n失败 %d 条\n' "$FAIL"
exit $([ "$FAIL" -eq 0 ] && echo 0 || echo 1)
