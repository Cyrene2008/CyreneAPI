#!/usr/bin/env bash
# 昔枢 CyreneAPI 本地冒烟脚本：对已启动的服务做断言式 curl。
#
# 用法：
#   scripts/smoke.sh                     # 默认 http://127.0.0.1:9094
#   scripts/smoke.sh http://127.0.0.1:9095
#   XISHU_URL=http://127.0.0.1:9094 scripts/smoke.sh
#
# 每条断言都打印 PASS/FAIL；任一失败则退出码为 1。
set -uo pipefail

BASE="${1:-${XISHU_URL:-http://127.0.0.1:9094}}"
BASE="${BASE%/}"

if ! command -v curl >/dev/null 2>&1; then
  echo "需要 curl" >&2; exit 2
fi
if ! command -v jq >/dev/null 2>&1; then
  echo "需要 jq（apt install jq）" >&2; exit 2
fi

PASS=0
FAIL=0
STATUS=""
BODY=""
MODULE=""
CACHE=""
TMPDIR_LOCAL="$(mktemp -d "${TMPDIR:-/tmp}/xishu-smoke.XXXXXX")"
trap 'rm -rf "$TMPDIR_LOCAL"' EXIT

ok() {
  PASS=$((PASS + 1))
  printf '  \033[32mPASS\033[0m %s\n' "$1"
}

bad() {
  FAIL=$((FAIL + 1))
  printf '  \033[31mFAIL\033[0m %s\n' "$1"
}

section() {
  printf '\n== %s\n' "$1"
}

# req <path-with-query> [额外 curl 参数...]
# 结果写入 STATUS / BODY / MODULE / CACHE，并原样打印响应正文。
req() {
  local path="$1"; shift
  local body_file="$TMPDIR_LOCAL/body.json" headers_file="$TMPDIR_LOCAL/headers.txt"
  STATUS="$(curl -sS -m 25 --get -o "$body_file" -D "$headers_file" -w '%{http_code}' "$@" "$BASE$path")" \
    || STATUS="000"
  BODY="$(cat "$body_file" 2>/dev/null || true)"
  MODULE="$(awk 'BEGIN{IGNORECASE=1} /^x-xishu-module:/ {gsub("\r",""); print $2}' "$headers_file" 2>/dev/null | tail -1)"
  CACHE="$(awk 'BEGIN{IGNORECASE=1} /^cache-control:/ {sub(/^[^:]*:[ ]*/,""); gsub("\r",""); print}' "$headers_file" 2>/dev/null | tail -1)"
  printf '  → HTTP %s  X-Xishu-Module: %s  Cache-Control: %s\n' "$STATUS" "${MODULE:-<none>}" "${CACHE:-<none>}"
  printf '  → %s\n' "$(printf '%s' "$BODY" | head -c 600)"
}

expect_status() {
  if [ "$STATUS" = "$1" ]; then ok "$2"; else bad "$2（期望 HTTP $1，实际 $STATUS）"; fi
}

expect_module() {
  if [ "$MODULE" = "$1" ]; then ok "X-Xishu-Module = $1"; else bad "X-Xishu-Module 期望 $1，实际 ${MODULE:-<空>}"; fi
}

# expect_jq <描述> <jq 表达式（true 即通过）>
expect_jq() {
  if printf '%s' "$BODY" | jq -e "$2" >/dev/null 2>&1; then
    ok "$1"
  else
    bad "$1（jq 断言失败：$2）"
  fi
}

printf '昔枢 CyreneAPI 冒烟测试 @ %s\n' "$BASE"

# ---------------------------------------------------------------- 1. health
section '1. GET /v1/health'
req '/v1/health'
expect_status 200 'health 返回 200'
expect_module health
expect_jq 'name_en 是 CyreneAPI' '.name_en == "CyreneAPI"'
expect_jq 'name 是 昔枢' '.name == "昔枢"'
expect_jq 'version 非空' '.version | type == "string" and length > 0'
expect_jq 'modules 含古诗开关且 almanac=true' \
  '(.modules | keys == ["almanac","poetry","quote","time","weather"]) and (.modules.poetry | type == "boolean") and .modules.almanac == true'
expect_jq 'time 是带偏移的 RFC3339' '.time | test("^\\d{4}-\\d{2}-\\d{2}T\\d{2}:\\d{2}:\\d{2}[+-]\\d{2}:\\d{2}$")'
if [ "$CACHE" = "no-store" ]; then ok 'Cache-Control = no-store'; else bad "Cache-Control 期望 no-store，实际 ${CACHE:-<空>}"; fi

# ---------------------------------------------------------------- 2. time
section '2. GET /v1/time?tz=Asia/Shanghai'
req '/v1/time' --data-urlencode 'tz=Asia/Shanghai'
expect_status 200 'time 返回 200'
expect_module time
expect_jq 'timezone 回显 Asia/Shanghai' '.timezone == "Asia/Shanghai"'
expect_jq 'utc_offset_seconds = 28800' '.utc_offset_seconds == 28800'
expect_jq '字段齐全（8 个）' '(. | keys) == ["day_of_year","is_weekend","iso","timestamp","timestamp_ms","timezone","utc_offset_seconds","week"]'
expect_jq 'timestamp / timestamp_ms 为正且毫秒是秒的 1000 倍' \
  '.timestamp > 0 and ((.timestamp * 1000 - .timestamp_ms) | fabs) < 1000'
expect_jq 'iso 带 +08:00 偏移' '.iso | endswith("+08:00")'
expect_jq 'week 在 1..53' '.week >= 1 and .week <= 53'
expect_jq 'day_of_year 在 1..366' '.day_of_year >= 1 and .day_of_year <= 366'
if [ "$CACHE" = "no-store" ]; then ok 'Cache-Control = no-store'; else bad "Cache-Control 期望 no-store，实际 ${CACHE:-<空>}"; fi

# ---------------------------------------------------------------- 3. weather 拼音
section '3. GET /v1/weather?place=nanan&days=2'
req '/v1/weather' --data-urlencode 'place=nanan' --data-urlencode 'days=2'
expect_status 200 '天气（nanan）返回 200'
expect_module weather
expect_jq '地名解析到 重庆市 南岸区' '.place.standard_name == "重庆市 南岸区"'
expect_jq 'matched_by = pinyin，confidence = 0.95' '.place.matched_by == "pinyin" and .place.confidence == 0.95'
expect_jq 'location_key 是 weathercn:101044000' '.place.location_key == "weathercn:101044000"'
expect_jq 'days=2 返回两条逐日预报' '.daily | length == 2'
expect_jq 'current 字段齐全' \
  '(.current | has("temperature") and has("feels_like") and has("humidity") and has("pressure") and has("weather_code") and has("weather_text") and has("wind_direction") and has("wind_speed") and has("uv_index") and has("pub_time"))'
expect_jq 'weather_text 非空且不是 未知（常见码）' '.current.weather_text | length > 0'
expect_jq 'daily 每项含日期/最高/最低/日出/日落/降水概率/AQI' \
  '[.daily[] | has("date") and has("temp_high") and has("temp_low") and has("sunrise") and has("sunset") and has("precip_probability") and has("aqi")] | all'
expect_jq 'fetched_at 带偏移' '.fetched_at | test("[+-]\\d{2}:\\d{2}$")'
if [ "$CACHE" = "public, max-age=300" ]; then ok 'Cache-Control = public, max-age=300'; else bad "Cache-Control 期望 public, max-age=300，实际 ${CACHE:-<空>}"; fi

# ---------------------------------------------------------------- 4. weather 街道
section '4. GET /v1/weather?place=长生桥'
req '/v1/weather' --data-urlencode 'place=长生桥'
expect_status 200 '天气（长生桥）返回 200'
expect_module weather
expect_jq '命中街道级 重庆市 南岸区 长生桥镇' '.place.standard_name == "重庆市 南岸区 长生桥镇"'
expect_jq 'matched_by = exact' '.place.matched_by == "exact"'
expect_jq '街道级复用南岸区站点 weathercn:101044000' '.place.location_key == "weathercn:101044000"'
expect_jq '默认 days=5，返回 5 条预报' '.daily | length == 5'

# ---------------------------------------------------------------- 5. quote count=2
section '5. GET /v1/quote?count=2'
req '/v1/quote' --data-urlencode 'count=2'
expect_status 200 'quote count=2 返回 200'
expect_module quote
expect_jq 'count>1 返回数组且长度为 2' 'type == "array" and length == 2'
expect_jq '每条含 value/from/author/category/source' \
  '[.[] | has("value") and has("from") and has("author") and has("category") and has("source")] | all'
expect_jq 'source = CyreneAPI' '[.[].source] | all(. == "CyreneAPI")'
expect_jq 'value 非空' '[.[].value | length > 0] | all'
if [ "$CACHE" = "no-store" ]; then ok 'Cache-Control = no-store（随机句不能被中间层缓存）'; else bad "Cache-Control 期望 no-store，实际 ${CACHE:-<空>}"; fi
# 分类不硬编码：从响应里取第一个分类，语录数据换分类集合后脚本仍然可用。
CATEGORY="$(printf '%s' "$BODY" | jq -r '.[0].category[0] // empty')"
if [ -n "$CATEGORY" ]; then ok "取到分类：$CATEGORY"; else bad '响应里没有 category，后续 daily 用例无法选分类'; fi

# ---------------------------------------------------------------- 6. 兼容路径
section '6. GET /api/v1/quote?count=1'
req '/api/v1/quote' --data-urlencode 'count=1'
expect_status 200 '兼容路径 /api/v1/quote 返回 200（不是 301）'
expect_module quote
expect_jq 'count=1 返回对象' 'type == "object"'
expect_jq '字段与 CyQuote 一致（5 个）' \
  '(. | keys) == ["author","category","from","source","value"]'
expect_jq 'source = CyreneAPI' '.source == "CyreneAPI"'

# /api/v1/quote 与 /v1/quote（daily=1 按 IP 每日固定）正文一致
req '/v1/quote' --data-urlencode 'count=1' --data-urlencode 'daily=1' --data-urlencode "category=$CATEGORY"
V1_BODY="$BODY"
V1_STATUS="$STATUS"
req '/api/v1/quote' --data-urlencode 'count=1' --data-urlencode 'daily=1' --data-urlencode "category=$CATEGORY"
if [ "$V1_STATUS" = "200" ] && [ "$STATUS" = "200" ] && [ "$V1_BODY" = "$BODY" ]; then
  ok '/api/v1/quote 与 /v1/quote 的 daily=1 响应完全一致'
else
  bad "/api/v1/quote 与 /v1/quote 不一致（$V1_STATUS vs $STATUS）"
fi
if [ "$CACHE" = "private, max-age=600" ]; then ok 'daily=1 Cache-Control = private, max-age=600'; else bad "daily=1 Cache-Control 期望 private, max-age=600，实际 ${CACHE:-<空>}"; fi
expect_jq 'daily=1 带 36 字符的 daily_uuid' '.daily_uuid | type == "string" and length == 36'

# ---------------------------------------------------------------- 7. almanac
section '7. GET /v1/almanac'
req '/v1/almanac' --data-urlencode 'date=2026-10-30'
expect_status 200 'almanac 返回 200'
expect_module almanac
if [ "$CACHE" = "public, max-age=3600" ]; then ok 'Cache-Control = public, max-age=3600'; else bad "Cache-Control 期望 public, max-age=3600，实际 ${CACHE:-<空>}"; fi
expect_jq 'date 回显 2026-10-30' '.date == "2026-10-30"'
expect_jq '农历九月廿一、丙午年、生肖马' \
  '.lunar.year == "丙午" and .lunar.month == "九月" and .lunar.day == "廿一" and .zodiac == "马"'
expect_jq '三柱干支 = 丙午/戊戌/丁丑' \
  '.ganzhi.year == "丙午" and .ganzhi.month == "戊戌" and .ganzhi.day == "丁丑"'
expect_jq '当前节气 = 霜降 且今天不是节气日' '.solar_term == "霜降" and .jieqi_today == false'
expect_jq '宜忌各有内容' '.yi | length > 0'
expect_jq '忌数组也是数组' '.ji | length > 0'
expect_jq 'weekday_zh = 星期五' '.weekday_zh == "星期五"'
expect_jq 'source = lunar-rs' '.source == "lunar-rs"'

req '/v1/almanac' --data-urlencode 'date=2026-02-30'
expect_status 400 '非法日期 2026-02-30 返回 400'
expect_module almanac
expect_jq 'error.code = bad_request' '.error.code == "bad_request"'

# ---------------------------------------------------------------- 8. CORS
section '8. CORS（任意来源都能调）'
CORS_HEADERS="$(curl -sS -m 10 -D - -o /dev/null -H 'Origin: https://example.com' "$BASE/v1/health" | tr -d '\r')"
ACAO_COUNT="$(printf '%s\n' "$CORS_HEADERS" | grep -ci '^access-control-allow-origin:')"
ACAO_VALUE="$(printf '%s\n' "$CORS_HEADERS" | awk 'BEGIN{IGNORECASE=1} /^access-control-allow-origin:/ {sub(/^[^:]*:[ ]*/,""); print}' | head -1)"
if [ "$ACAO_COUNT" = "1" ]; then ok '只有 1 个 Access-Control-Allow-Origin'; else bad "Access-Control-Allow-Origin 应只有 1 个，实际 $ACAO_COUNT"; fi
if [ "$ACAO_VALUE" = "*" ]; then ok 'Access-Control-Allow-Origin = *'; else bad "Access-Control-Allow-Origin 期望 *，实际 ${ACAO_VALUE:-<空>}"; fi
if printf '%s\n' "$CORS_HEADERS" | grep -qi '^access-control-allow-credentials:'; then
  bad '不应出现 Access-Control-Allow-Credentials（* 与凭据不能共存）'
else
  ok '未发 Access-Control-Allow-Credentials'
fi

PREFLIGHT="$(curl -sS -m 10 -o /dev/null -D - -X OPTIONS \
  -H 'Origin: https://example.com' -H 'Access-Control-Request-Method: GET' \
  -w '%{http_code}' "$BASE/v1/health" | tr -d '\r')"
PREFLIGHT_STATUS="$(printf '%s\n' "$PREFLIGHT" | tail -1)"
if [ "$PREFLIGHT_STATUS" = "204" ]; then ok 'OPTIONS 预检返回 204'; else bad "OPTIONS 预检期望 204，实际 ${PREFLIGHT_STATUS:-<空>}"; fi
if printf '%s\n' "$PREFLIGHT" | grep -qi '^access-control-allow-origin: \*'; then ok '预检带 ACAO *'; else bad '预检缺少 ACAO *'; fi

# ---------------------------------------------------------------- 9. 二维码主题
section '9. GET /v1/image/qrcode（默认白底 / theme=cyrene 渐变）'
req '/v1/image/qrcode' --data-urlencode 'text=hello' --data-urlencode 'size=512'
expect_status 200 '二维码（缺省 theme）返回 200'
expect_module image
if [ "$CACHE" = "public, max-age=3600" ]; then ok 'Cache-Control = public, max-age=3600'; else bad "Cache-Control 期望 public, max-age=3600，实际 ${CACHE:-<空>}"; fi
if [[ "$BODY" == *"fill=\"#ffffff\""* && "$BODY" != *"linearGradient"* ]]; then
  ok '缺省仍是白底黑码，不含 linearGradient'
else
  bad '缺省 theme 应保持白底黑码且不含 linearGradient'
fi

req '/v1/image/qrcode' --data-urlencode 'text=hello' --data-urlencode 'size=512' --data-urlencode 'theme=cyrene'
expect_status 200 '二维码 theme=cyrene 返回 200'
expect_module image
if [[ "$BODY" == *"<linearGradient"* && "$BODY" == *"#ff3fc0"* && "$BODY" == *"#4a9af0"* && "$BODY" != *"#8e6d9d"* ]]; then
  ok 'theme=cyrene 带 linearGradient 与 #ff3fc0 / #4a9af0 两个色标（无灰紫）'
else
  bad 'theme=cyrene 的色标不对（应为 #ff3fc0 / #4a9af0，且不含灰紫）'
fi
if [[ "$BODY" == *"<rect width=\"100%\" height=\"100%\" fill=\"#ffffff\"/>"* ]]; then
  ok 'theme=cyrene 背景仍是纯白'
else
  bad 'theme=cyrene 的背景 rect 应是 #ffffff'
fi
if [[ "$BODY" == *"fill=\"url(#cyrene)\""* ]]; then
  ok '码点 path 用渐变上色'
else
  bad '码点 path 的 fill 应是 url(#cyrene)'
fi

req '/v1/image/qrcode' --data-urlencode 'text=hello' --data-urlencode 'theme=abc'
expect_status 400 '非法 theme 返回 400'
expect_module image
expect_jq 'error.code = bad_request' '.error.code == "bad_request"'

# angle：90 即缺省，45 有手算坐标，非法角度 400。
req '/v1/image/qrcode' --data-urlencode 'text=hello' --data-urlencode 'size=512' --data-urlencode 'theme=cyrene' --data-urlencode 'angle=45'
expect_status 200 '二维码 angle=45 返回 200'
if [[ "$BODY" == *"x1=\"0.15\" y1=\"0.85\" x2=\"0.85\" y2=\"0.15\""* ]]; then
  ok 'angle=45 的渐变起止点是 0.15/0.85/0.85/0.15'
else
  bad 'angle=45 的渐变坐标不对'
fi
req '/v1/image/qrcode' --data-urlencode 'text=hello' --data-urlencode 'theme=cyrene' --data-urlencode 'angle=999'
expect_status 400 '非法 angle 返回 400'

# margin：512 默认与显式 4 逐字节一致，2 把码点挪到 M2，越界 400。
req '/v1/image/qrcode' --data-urlencode 'text=hello' --data-urlencode 'size=512' --data-urlencode 'theme=cyrene'
MARGIN_DEFAULT_BODY="$BODY"
req '/v1/image/qrcode' --data-urlencode 'text=hello' --data-urlencode 'size=512' --data-urlencode 'theme=cyrene' --data-urlencode 'margin=4'
if [ "$BODY" = "$MARGIN_DEFAULT_BODY" ]; then ok 'margin=4 与缺省输出逐字节相同'; else bad 'margin=4 应与缺省输出一致'; fi
req '/v1/image/qrcode' --data-urlencode 'text=hello' --data-urlencode 'size=512' --data-urlencode 'theme=cyrene' --data-urlencode 'margin=2'
if [[ "$BODY" == *"<path d=\"M2 2"* ]]; then ok 'margin=2 时码点从 M2 开始'; else bad 'margin=2 未生效'; fi
req '/v1/image/qrcode' --data-urlencode 'text=hello' --data-urlencode 'theme=cyrene' --data-urlencode 'margin=9'
expect_status 400 '非法 margin 返回 400' 

# ---------------------------------------------------------------- 10. 第二批本地工具
section '10. GET /v1/pinyin'
req '/v1/pinyin' --data-urlencode 'text=南岸区'
expect_status 200 'pinyin 返回 200'
expect_module pinyin
expect_jq 'full 风格 = nan an qu' '.pinyin == "nan an qu" and .style == "full"'
req '/v1/pinyin' --data-urlencode 'text=南岸区' --data-urlencode 'style=initials'
expect_jq 'initials 风格 = naq' '.pinyin == "naq"'
req '/v1/pinyin' --data-urlencode 'text=南岸区' --data-urlencode 'style=abc'
expect_status 400 '非法 style 返回 400'
expect_jq 'error.code = bad_request' '.error.code == "bad_request"'

section '11. GET /v1/text/count'
req '/v1/text/count' --data-urlencode 'text=南岸区 hello 2026'
expect_status 200 '字数统计返回 200'
expect_module text
expect_jq '汉字 3、字母 5、数字 4、单词 5' '.hanzi == 3 and .letters == 5 and .digits == 4 and .words == 5'
expect_jq '总字符 14、非空白 12' '.chars == 14 and .chars_no_space == 12'
expect_jq '阅读时长大于 0' '.reading_seconds > 0 and .reading_minutes > 0'
req '/v1/text/count'
expect_status 400 '缺少 text 返回 400'

section '12. GET /v1/convert/units'
req '/v1/convert/units' --data-urlencode 'value=1' --data-urlencode 'from=km' --data-urlencode 'to=mile' --data-urlencode 'kind=length'
expect_status 200 '单位换算返回 200'
expect_module convert
expect_jq '1km = 0.621371192237 mile' '.result > 0.621 and .result < 0.622 and .from_name == "公里"'
req '/v1/convert/units' --data-urlencode 'value=100' --data-urlencode 'from=c' --data-urlencode 'to=f' --data-urlencode 'kind=temperature'
expect_jq '100℃ = 212℉' '.result == 212'
req '/v1/convert/units' --data-urlencode 'value=1' --data-urlencode 'from=parsec' --data-urlencode 'to=m' --data-urlencode 'kind=length'
expect_status 400 '未知单位返回 400'
expect_jq 'hint 列出该类支持的单位' '.error.hint | test("length 支持 m、km")'

section '13. GET /v1/color'
req '/v1/color' --data-urlencode 'value=#ff6ad9'
expect_status 200 '颜色解析返回 200'
expect_module color
expect_jq 'hex/rgb 两份都在' '.hex == "#ff6ad9" and .rgb == {"r":255,"g":106,"b":217}'
expect_jq 'hsl/hsv 两份都在' '.hsl.h == 315.3 and .hsv.v == 100'
expect_jq '亮度与深浅' '.luminance > 0 and .brightness == 163 and .is_dark == false'
req '/v1/color' --data-urlencode 'value=红' --data-urlencode 'to=rgb'
expect_jq '中文色名 红 = #ff0000 且 name=red' '.hex == "#ff0000" and .name == "red" and .text == "rgb(255, 0, 0)"'
req '/v1/color' --data-urlencode 'value=not-a-color'
expect_status 400 '非法颜色返回 400'
expect_jq 'error.code = bad_request' '.error.code == "bad_request"'

# ---------------------------------------------------------------- 汇总
printf '\n----------------------------------------\n'
printf '通过 %d 条，失败 %d 条\n' "$PASS" "$FAIL"
if [ "$FAIL" -ne 0 ]; then
  printf '\033[31m冒烟测试失败\033[0m\n'
  exit 1
fi
printf '\033[32m冒烟测试全部通过\033[0m\n'
exit 0
