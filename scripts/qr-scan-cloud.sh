#!/usr/bin/env bash
# 云机侧二维码验收：SVG 必须由**已部署**的二进制出，PNG 也必须在云机上栅格化。
#
# 为什么不在家机上跑：家机的构建产物不等于用户实际拿到的响应；线上验收只认云机出的图。
# 云机 /usr/bin 带 chattr 锁，装不了包，所以 rsvg-convert / zbarimg 解到 /opt/xishu/tools。
#
# 用法（在 oldhouse 上跑）：
#   bash /opt/xishu/qr-scan-cloud.sh            # 输出到 /opt/xishu/qr-png
#   bash /opt/xishu/qr-scan-cloud.sh /tmp/qr    # 指定输出目录
# 家机复核（扫的是云机出的图）：
#   scp -r oldhouse:/opt/xishu/qr-png <家机目标目录>
#   zbarimg --quiet --raw <目录>/*.png
set -u
BASE="${BASE:-http://127.0.0.1:9094}"
TOOLS="${TOOLS:-/opt/xishu/tools/usr/bin}"
OUT="${1:-/opt/xishu/qr-png}"
RSVG="$TOOLS/rsvg-convert"
ZBAR="$TOOLS/zbarimg"
FAIL=0

if [ ! -x "$RSVG" ] || [ ! -x "$ZBAR" ]; then
  echo "缺少 $RSVG 或 $ZBAR：见脚本头部的解包说明" >&2
  exit 2
fi
mkdir -p "$OUT"
rm -f "$OUT"/*.png "$OUT"/manifest.txt

# render <文件名> <size> <text> [theme] [angle]
render() {
  local name="$1" size="$2" text="$3" theme="${4:-default}" angle="${5:-}" margin="${6:-}" svg png decoded
  svg="$(mktemp)" png="$OUT/$name.png"
  local args=(-s -G -o "$svg" -w '%{http_code}' "$BASE/v1/image/qrcode"
    --data-urlencode "text=$text" --data-urlencode "size=$size" --data-urlencode "theme=$theme")
  [ -n "$angle" ] && args+=(--data-urlencode "angle=$angle")
  [ -n "$margin" ] && args+=(--data-urlencode "margin=$margin")
  local code
  code="$(curl "${args[@]}")" || code=000
  # image 模块线上限流 30/min：撞上就等一分钟再来一次。
  if [ "$code" = "429" ]; then
    sleep 65
    code="$(curl "${args[@]}")" || code=000
  fi
  if [ "$code" != "200" ] || [ ! -s "$svg" ] || ! grep -q viewBox "$svg"; then
    printf 'FAIL %s（HTTP %s）\n' "$name" "$code"
    FAIL=$((FAIL + 1)); rm -f "$svg"; sleep 3; return
  fi
  "$RSVG" -w "$size" -h "$size" "$svg" -o "$png" 2>/dev/null
  decoded="$("$ZBAR" --quiet --raw "$png" 2>/dev/null)"
  if [ "$decoded" = "$text" ]; then
    printf 'ok   %s（%s）\n' "$name" "${decoded:0:20}"
    printf '%s\t%s\n' "$name.png" "$decoded" >> "$OUT/manifest.txt"
  else
    printf 'FAIL %s（扫码结果：%s）\n' "$name" "${decoded:0:40}"
    FAIL=$((FAIL + 1))
  fi
  rm -f "$svg"
  sleep 3
}

URL='https://api.cyrene.hk/v1/almanac?date=2026-10-30&tz=Asia%2FShanghai&ref=nightly-scan-check&payload=0123456789abcdefghijklmnopqrstuvwxyz'
TEXTS=("hello" "南岸区长生桥镇" "$URL")
# size 只允许 512–2048，就按边界与常用值扫。
SIZES=(512 768 1024 2048)
for theme in default cyrene; do
  for size in "${SIZES[@]}"; do
    for text in "${TEXTS[@]}"; do
      render "$theme-$size-$(printf '%s' "${text:0:6}" | tr -c 'A-Za-z0-9' '_')" "$size" "$text" "$theme"
    done
  done
done
# 全部角度 × 全部尺寸：角度换到竖向/斜向时码点对比度最弱。
for size in "${SIZES[@]}"; do
  for angle in 0 45 135 270 360; do
    render "cyrene-$size-angle$angle-hello" "$size" "hello" cyrene "$angle"
  done
done
# 静默区 1–8 × 两个尺寸：margin=1 最容易因为贴边扫不动，必须单独量。
for size in 512 1024; do
  for margin in 1 2 3 4 5 6 7 8; do
    render "cyrene-$size-margin$margin-hello" "$size" "hello" cyrene "" $margin
  done
done

printf '\n云机侧合计失败 %d 条，PNG 共 %s 张，输出目录 %s\n' "$FAIL" "$(ls "$OUT"/*.png 2>/dev/null | wc -l)" "$OUT"
exit $([ "$FAIL" -eq 0 ] && echo 0 || echo 1)
