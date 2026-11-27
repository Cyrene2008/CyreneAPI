# 昔枢 CyreneAPI

一个公开、只读的「公共事实」接口：**时间、天气（中国大陆）、语录、地名解析**，
外加 Base64 / 哈希 / JSON / 时区换算 / 随机数 / 二维码几个**纯本地计算**的小工具。

线上长期跑在 **https://api.cyrene.hk**，接口文档与落地页同在这个域名下，打开就能问；
**不用注册、不用 API Key**，服务本身不种登录态 cookie，也不会记住你是谁。

Rust 单二进制 `xishu`，axum 0.8 + tokio，无数据库、无账号，**只读、无状态**。
适合时钟页面、罗盘、点名器、脚本这类调用方。代码以 **GPL-3.0** 发布，
想读、想改、想拿去搭一个自己的，都请便。

- 默认监听 `127.0.0.1:9094`（若同机端口被占可在 `config.json` 改）
- 数据与配置放在二进制同目录：`config.json` + `data/`
- 接口文档：`GET /v1/openapi.json`（手写 OpenAPI 3.1，已编译进二进制）

## 目录结构

```
CyreneAPI/
├── Cargo.toml
├── .gitignore
├── config.example.json        # 配置样例（首次启动会自动生成 config.json）
├── assets/openapi.json        # OpenAPI 3.1，include_str! 打进二进制
├── www/                       # 落地页构建产物（不入库，由前端仓库构建后拷入）
├── data/
│   ├── places.jsonc           # 地名索引（必需；缺失则启动失败）
│   ├── quotes.example.jsonc   # 公开的最小示例，供本地开发与测试
│   └── quotes.jsonc           # 私有语录库（不提交；缺失则 quote 模块自动关闭）
├── src/                       # config / error / cache / ratelimit / place / state / web / modules
├── scripts/
│   ├── gen_places.py          # 从小米公开接口抓取并生成 data/places.jsonc
│   ├── smoke.sh               # 本地冒烟（断言式 curl）
│   └── xishu.service          # systemd 单元
└── tests/
    ├── api.rs                 # 集成测试（本地起服务 + mock 上游，离线可跑）
    └── fixtures/              # 真实小米天气 / 地名搜索响应录制
```

## 编译与运行

```bash
cargo build --release          # 产物 target/release/xishu
cargo test                     # 单元 + 集成测试，全部离线
```

程序按**二进制所在目录**找 `config.json` 和 `data/`，与当前工作目录无关。因此部署时
把这三样放在同一目录：

```bash
install -d /opt/xishu
install -m 755 target/release/xishu /opt/xishu/xishu
install -m 644 config.example.json /opt/xishu/config.json   # 或首次启动自动生成
cp -r data /opt/xishu/data
/opt/xishu/xishu
```

- `config.json` 不存在时会用内置默认值生成一份再启动（`listen` 即 `127.0.0.1:9094`）。
- `data/places.jsonc` 缺失、为空、格式错误或含非大陆站点 → **启动失败**并打印具体原因。
- `data/quotes.jsonc` 是私有数据，不提交到仓库；仓库只带 `quotes.example.jsonc`。缺失 → quote 模块自动置 false，不阻塞启动。部署时把最新文件放到二进制旁的 `data/quotes.jsonc`。
- `data/quotes.jsonc` 与 `data/places.jsonc` 支持热重载：保存后自动重新加载，无需重启；解析失败会保留旧数据并在日志里报错。

systemd（详见 `scripts/xishu.service`）：

```bash
useradd --system --no-create-home --shell /usr/sbin/nologin xishu
chown -R xishu:xishu /opt/xishu
install -m 644 scripts/xishu.service /etc/systemd/system/xishu.service
systemctl daemon-reload && systemctl enable --now xishu
```

`WorkingDirectory`/`ExecStart` 均为 `/opt/xishu`；单元里的 `ReadWritePaths=/opt/xishu`
是给首次生成 `config.json` 留的写权限，其余路径只读。

## 落地页与部署

`/` 以及所有非 `/v1`、非 `/api/v1` 的路径由静态落地页提供。页面本体**不在本仓库**：
它由前端源码单独构建，产物拷进二进制同目录的 `www/`。所以 `www/`
不入库（见 `.gitignore`），服务端只负责把文件回给浏览器。

```bash
# 在前端仓库里构建，然后把产物拷到部署目录
npm run build
rsync -a --delete dist/ /opt/xishu/www/
systemctl restart xishu
```

`www/` 和 `config.json`、`data/` 一样按**二进制所在目录**定位，与当前工作目录无关。
没有 `www/` 也能正常启动，只是根路径会回 JSON 404。

路径优先级：

| 请求 | 结果 |
| --- | --- |
| `/v1/*`、`/api/v1/*` | API；不存在的 API 路径仍是统一 `{"error":{"code":"not_found",...}}`，不会被 `index.html` 顶掉 |
| `www/` 下真实存在的文件 | 直接返回该文件（`GET` / `HEAD`） |
| 其余路径 | 回落 `www/index.html`，交给前端路由 |

缓存策略：

| 响应 | `Cache-Control` |
| --- | --- |
| `index.html`（含 SPA 回落出来的入口页） | `no-cache`，每次回源校验，部署后立刻生效 |
| `/assets/` 下的构建产物 | `public, max-age=31536000, immutable`（文件名带内容 hash，可常年缓存） |
| 其他静态文件（`favicon.ico`、`robots.txt` 等） | `public, max-age=3600` |
| `/v1/quote`（非 `daily`） | `no-store`：每次都是随机句，任何中间层缓存（nginx / CF）都会让所有人 60 秒内拿到同一句 |
| `/v1/quote?daily=1` | `private, max-age=600`：内容因 IP 而异，只允许调用方私有缓存 |
| `/v1/weather` | `public, max-age=300`：天气 5 分钟内不会变，允许共享缓存 |
| `/v1/image/qrcode` | `public, max-age=3600`：同一 `text`/`size`/`theme` 输出恒定，幂等，可安全缓存 |
| `/v1/almanac` | `public, max-age=3600`：同一天的农历、干支、节气与宜忌不会变，允许共享缓存 |
| 其余 API（`health`、`time`、`openapi.json`、`text`、`convert`、`misc`、`district`、`pinyin`、`color`） | `no-store` |
| 所有错误体（400/404/429/501/500） | `no-store`，与状态码无关 |

落地页响应**不带** `X-Xishu-Module`——那个头只属于 API。`www/` 不存在或没有
`index.html` 时，根路径返回与 API 相同的统一错误体（`Content-Type:
application/json; charset=utf-8`、`Cache-Control: no-store`），既不会 panic 也不会 500。

## 配置 `config.json`

```json
{
  "listen": "127.0.0.1:9094",
  "default_tz": "Asia/Shanghai",
  "modules": {"time": true, "weather": true, "quote": true, "almanac": true},
  "weather": {
    "upstream": "https://weatherapi.market.xiaomi.com/wtr-v3/weather/all",
    "app_key": "weather20151024",
    "sign": "zUFJoAR2ZVrDy1vF3D07",
    "cache_ttl_seconds": 600,
    "timeout_seconds": 10
  },
  "quote": {"daily_seed_salt": "xishu"},
  "cache_ttl_seconds": {"place": 3600},
  "ratelimit": {
    "enabled": true,
    "per_minute": 30,
    "per_module": {"default": 30, "time": 60, "weather": 20, "quote": 10, "health": 0,
                   "text": 30, "convert": 30, "misc": 30, "image": 30, "district": 30,
                   "pinyin": 30, "color": 30, "almanac": 20}
  },
  "log_level": "info"
}
```

| 字段 | 类型 | 默认 | 说明 |
| --- | --- | --- | --- |
| `listen` | string | `127.0.0.1:9094` | 监听地址。9094 端口强制只能绑 `127.0.0.1`，其它端口可改 |
| `default_tz` | string | `Asia/Shanghai` | 默认 IANA 时区；`/v1/time` 不传 `tz` 时使用 |
| `modules.time` | bool | `true` | 关闭后 `/v1/time` 返回 501 `module_disabled` |
| `modules.weather` | bool | `true` | 同上，作用于 `/v1/weather` |
| `modules.quote` | bool | `true` | 同上，作用于 `/v1/quote`；语录文件缺失时会自动变 false |
| `modules.almanac` | bool | `true` | 关闭后 `/v1/almanac` 返回 501 `module_disabled`；开启时纯本地算，不请求任何上游 |
| `weather.upstream` | string | 小米天气 all 接口 | 天气上游完整 URL，必须是 http(s)；可指向本地桩服务便于调试 |
| `weather.app_key` | string | `weather20151024` | 上游 `appKey` 参数 |
| `weather.sign` | string | `zUFJoAR2ZVrDy1vF3D07` | 上游 `sign` 参数 |
| `weather.cache_ttl_seconds` | 整数 | `600` | 天气缓存 TTL，缓存键为 `<location_key>:<days>` |
| `weather.timeout_seconds` | 整数 | `10` | 出站请求超时（连接与整体），必须 > 0 |
| `quote.daily_seed_salt` | string | `xishu` | `daily=1` 的 HMAC-SHA256 密钥：同时决定 `daily_uuid` 与取句，改它即全员换句；外人没有它就无法从 uuid 反推 IP |
| `cache_ttl_seconds.place` | 整数 | `3600` | 上游兜底解析结果写回内存索引的存活秒数（仅进程内，不落盘） |
| `ratelimit.per_minute` | 整数 | `30` | 总兜底额度：`per_module` 里既没有该模块也没有 `default` 时才用它；启用时须 > 0 |
| `ratelimit.per_module` | object | 见下表 | 按模块（服务）分级的每 IP 每分钟额度；`default` 键是未列出模块的兜底，`0` = 该模块不计入限流；整段缺失时自动继承默认表 |
| `ratelimit.enabled` | bool | `true` | 关闭后全部不限流 |
| `log_level` | string | `info` | tracing env filter；也可用环境变量 `RUST_LOG` 覆盖 |

配置解析使用 `serde` + `deny_unknown_fields`：**拼错字段名会启动失败**，不会静默忽略。

## 接口清单

所有响应 `Content-Type: application/json; charset=utf-8`，并带
`X-Xishu-Module: <模块>`、`Cache-Control` 与 CORS 头（见下）。

统一错误体：

```json
{"error":{"code":"not_found","message":"地点没有认出来","hint":"试试南岸区 或 nanan"}}
```

`error.code` 取值：`bad_request`(400) / `not_found`(404) / `rate_limited`(429) /
`upstream_error`(502) / `module_disabled`(501) / `internal`(500)。

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| GET | `/v1/health` | 服务身份、版本、实际模块状态；不缓存、不计入限流 |
| GET | `/v1/time?tz=` | 当前时间（秒/毫秒/ISO/时区/偏移/ISO 周/年内第几天/是否周末）；`no-store` |
| GET | `/v1/weather?place=&days=&raw=` | 地名解析 + 天气；`days` 1–15 默认 5；缓存 `public, max-age=300` |
| GET | `/v1/quote?category=&count=&daily=&tz=` | 语录；`count` 1–10 默认 1；`category` 可重复或逗号分隔；非 daily 为 `no-store`（随机句不能被中间层缓存），`daily=1` 时 `private, max-age=600` 并多一个 `daily_uuid` |
| GET | `/v1/quote/categories` | 分类列表、各分类条数与总数；分类来自私有语录数据 |
| GET | `/v1/quote/count?category=` | 缺省返回全部分类计数与总数；给 `category` 时返回该分类条数 |
| GET | `/v1/almanac?date=&tz=` | 农历黄历：农历日期、干支、生肖、当前节气、节日与当日宜忌；`date` 缺省为配置时区的当天；缓存 `public, max-age=3600` |
| GET | `/v1/text/base64?mode=&text=` | Base64 编解码；`mode` 默认 `encode`；解码非法 400 |
| GET | `/v1/text/hash?algo=&text=` | MD5/SHA-1/SHA-256，小写十六进制；`algo` 默认 `sha256` |
| GET | `/v1/text/count?text=` | 字数统计：汉字/英文字母/数字/单词/总字符/非空白字符 + 大致阅读时长 |
| GET | `/v1/convert/json?text=&indent=` | JSON 格式化/压缩；`indent` 0–8 默认 2，0 即压缩；非法给行列号 |
| GET | `/v1/convert/units?value=&from=&to=&kind=` | 单位换算：长度/重量/温度/面积/体积/数据/速度七类；未知单位 400 并列出该类支持的单位 |
| GET | `/v1/color?value=&to=` | 颜色格式互转：hex / rgb / hsl / hsv 四份 + 亮度与是否深色 |
| GET | `/v1/pinyin?text=&style=` | 汉字转拼音：`full` 全拼、`initials` 声母、`tone` 带声调 |
| GET | `/v1/time/convert?from=&to=&at=` | 两地时区换算；`at` 为 RFC3339 或 Unix 秒，缺省当前时刻 |
| GET | `/v1/misc/date-diff?from=&to=&unit=` | 日期差；`unit` 为 `days`/`weeks`/`hours` |
| GET | `/v1/misc/random?type=&min=&max=&length=&count=` | 随机 int / string / uuid v4；`count` 1–20 |
| GET | `/v1/image/qrcode?text=&size=&format=&theme=&angle=&margin=` | 二维码 SVG；`size` 512–2048；`text` ≤ 512 字节；`theme` 为 `default`（白底黑码，缺省）或 `cyrene`（码点用 `#ff3fc0`→`#4a9af0` 两端渐变上色，对白底 3.12:1 / 2.93:1），`angle` 给渐变方向（0–360 整数，默认 90 = 从左到右），`margin` 给静默区宽度（1–8，默认 4） |
| GET | `/v1/district?query=&level=` | 本地行政区划解析；`level` 可过滤层级；认不出 404 |
| GET | `/v1/openapi.json` | 静态 OpenAPI 3.1 |
| GET | `/api/v1/time` | 与 `/v1/time` **完全等价**（同一 handler，非 301） |
| GET | `/api/v1/weather` | 同上 |
| GET | `/api/v1/quote`、`/api/v1/quote/categories`、`/api/v1/quote/count` | 同上 |
| GET | `/api/v1/almanac` | 同上 |
| GET | `/api/v1/text/base64`、`/api/v1/text/hash`、`/api/v1/text/count` | 同上 |
| GET | `/api/v1/convert/json`、`/api/v1/convert/units`、`/api/v1/color` | 同上 |
| GET | `/api/v1/time/convert` | 同上 |
| GET | `/api/v1/pinyin` | 同上 |
| GET | `/api/v1/misc/date-diff`、`/api/v1/misc/random` | 同上 |
| GET | `/api/v1/image/qrcode`、`/api/v1/district` | 同上 |

示例：

```bash
curl -s '127.0.0.1:9094/v1/health'
curl -s '127.0.0.1:9094/v1/time?tz=Asia/Shanghai'
curl -s '127.0.0.1:9094/v1/weather?place=nanan&days=2'
curl -s '127.0.0.1:9094/v1/weather?place=%E9%95%BF%E7%94%9F%E6%A1%A5'
curl -s '127.0.0.1:9094/v1/quote?count=2&category=%E5%8A%B1%E5%BF%97'
curl -s '127.0.0.1:9094/api/v1/quote?count=1'
```

`/v1/quote` 的返回字段与既有语录服务完全一致（`value` / `from` / `author` / `category` /
`source`），老客户端换域名即可。`count=1` 返回对象，`count>1` 返回数组。

`daily=1` 是「**每个 IP 每天固定**」：服务端用 `quote.daily_seed_salt` 作 HMAC-SHA256
密钥，对 `<客户端 IP>|<请求时区的当天日期>` 取前 16 字节生成 `daily_uuid`，再按
`HMAC(salt, "<daily_uuid>|<排序去重后的分类，逗号连接>") % 池大小` 取句。于是：

- 同一天、同一处网络（同一出口 IP）多次请求，拿到的永远是同一个 `daily_uuid` 与同一句；
- 换 IP、换日期、或换分类集合都会换句（换分类时 `daily_uuid` 不变）；
- `daily=1` 的响应因人而异，缓存头是 `private, max-age=600`（不能 `public`，否则中间缓存会串味）；
- 非 daily 响应**不带** `daily_uuid`，字段仍是原来的 5 个；缓存头是 `no-store`——
  「随机」只存在于应用层，nginx 之类的中间层只认 `public` / `max-age`，一旦允许公共缓存，
  60 秒内所有调用方都会拿到同一句（这就是曾经的线上 bug）。

日期用的时区可由 `tz` 指定（IANA 名，缺省 `default_tz`），非法时区返回 400。
服务端**不落库、不存 IP**，`daily_uuid` 只是当场算出来的。这里必须用 HMAC 而不是裸哈希：
IPv4 只有 43 亿个可能值，`sha256(ip|date)` 可以被离线枚举反推出调用方 IP；带密钥后，
没有 `daily_seed_salt` 的人无法反推。

### CORS

公开只读、无鉴权、不依赖 cookie，所以跨域一律放开：**应用层是唯一来源**——`src/modules/mod.rs`
最外层的 `cors` 中间件对**所有响应**（API、错误体、落地页、静态资源）发

```
Access-Control-Allow-Origin: *
Access-Control-Allow-Methods: GET, HEAD, OPTIONS
Access-Control-Allow-Headers: *
Access-Control-Max-Age: 86400
```

`OPTIONS` 预检直接回 `204`，不跑业务逻辑、也不计入限流（未知路径同样如此）。
`*` 与凭据不能共存，所以**不发** `Access-Control-Allow-Credentials`——服务本来也不需要凭据。
nginx 侧不再写任何 `Access-Control-*`，否则会出现两个 ACAO 头，浏览器会直接拒绝这次跨域请求。
例外只有一处：`/assets/` 的静态文件由 nginx 的静态 location 直接发（根本不进应用），
那里单独补了 `Access-Control-Allow-Origin: "*"`；API 与落地页仍然只由应用层发头。

### 农历黄历（`/v1/almanac`）

`lunar-rs`（寿星天文历算法）在本地算，不请求任何上游；日期范围 1900–2100，超出返回 400。
参数：`date`（`YYYY-MM-DD`，缺省为 `tz` 对应的当天）、`tz`（IANA 名，只用来确定「今天」是哪一天）。
响应字段：`date`、`lunar`（`year`/`month`/`day`/`text`）、`zodiac`、`ganzhi`（年/月/日三柱）、
`solar_term`（当前节气，如 `霜降`）、`jieqi_today`（今天是否恰好节气）、`festivals`、`yi`/`ji`
（当日宜忌）、`weekday_zh`、`timezone`、`source`（固定 `lunar-rs`）。
闰月写作 `闰六月`，节气从当天往回最多 16 天定位；宜忌一天不变，响应 `public, max-age=3600`。

```bash
curl -s '127.0.0.1:9094/v1/almanac?date=2026-10-30'
curl -s '127.0.0.1:9094/v1/almanac'   # 配置时区的今天
```

### 本地工具接口

这 12 个接口**全部是纯本地计算**：不访问任何上游、不写盘、不依赖数据库，参数只用于当次计算。
`/api/v1/*` 与 `/v1/*` 挂同一个 handler（不是 301），参数、响应与限流桶完全共用。
除二维码外响应都是 `application/json; charset=utf-8`；错误仍是统一三字段错误体。

| 接口 | 参数 | 说明 |
| --- | --- | --- |
| `/v1/text/base64` | `text`（必填，≤8192 字节）、`mode`=`encode`/`decode`（默认 `encode`） | 标准 Base64 编码；解码接受无填充与 URL-safe 变体，非法输入或结果不是 UTF-8 都返回 400 |
| `/v1/text/hash` | `text`（必填，≤8192 字节）、`algo`=`md5`/`sha1`/`sha256`（默认 `sha256`） | 小写十六进制摘要，算法名大小写不敏感；`sha256("abc") = ba7816bf…f20015ad` |
| `/v1/text/count` | `text`（必填，≤8192 字节） | 给出 `chars`/`chars_no_space`/`hanzi`/`letters`/`digits`/`words`/`reading_seconds`/`reading_minutes`；单词数按「英文连续字母数字串 + 单个汉字」累计，阅读时长按中文 300 字/分钟、英文 200 词/分钟估算 |
| `/v1/convert/json` | `text`（必填，≤8192 字节）、`indent`=0–8（默认 2） | 合法 JSON 按 indent 格式化，`indent=0` 压缩成单行并保留键序；非法只回「第 N 行第 M 列（类别）」，**不回显原文** |
| `/v1/convert/units` | `value`（必填，数字）、`from`、`to`（必填）、`kind`=`length`/`weight`/`temperature`/`area`/`volume`/`data`/`speed`（默认 `length`） | 七类单位互转，`from`/`to` 大小写不敏感并认别名（`meters`、`米`、`m/s`…）；数据按 1024 进位、温度走摄氏度换算；结果保留约 12 位有效数字，未知单位 400 且 hint 列出该类全部单位 |
| `/v1/color` | `value`（必填）、`to`=`hex`/`rgb`/`hsl`/`hsv`（默认 `hex`） | 接受 `#ff6ad9`、`#f6d`、`rgb(…)`、`hsl(…)`、`hsv(…)` 与 24 个中英文色名；无论 `to` 取什么，都同时返回四种写法，外加 `luminance`（WCAG 相对亮度）、`brightness`（0–255 感知亮度）与 `is_dark` |
| `/v1/time/convert` | `from`（默认 `default_tz`）、`to`（必填）、`at`（可选） | `at` 支持 RFC3339 或 Unix 秒，缺省当前时刻；返回两侧的 `iso`/`offset`/`weekday`/`weekday_zh`/`date`/`local_time`，并给 `same_offset` |
| `/v1/misc/date-diff` | `from`、`to`（必填，`YYYY-MM-DD`）、`unit`=`days`/`weeks`/`hours`（默认 `days`） | 按日历日计算，反向为负；`weeks` 为整天数除以 7 截断，`hours` 为整天数 ×24，并给 `same_day` 与两端星期 |
| `/v1/misc/random` | `type`=`int`/`string`/`uuid`（默认 `int`）、`min`/`max`（int，默认 1–100 闭区间）、`length`（string，1–128，默认 16）、`count`=1–20 | 字符串为大小写字母+数字，`uuid` 为 v4；`count=1` 返回对象、`count>1` 返回数组，与 quote 一致 |
| `/v1/image/qrcode` | `text`（必填，≤512 字节）、`size`=512–2048（默认 512）、`format`=`svg`、`theme`=`default`/`cyrene`（默认 `default`）、`angle`=0–360 整数（默认 90）、`margin`=1–8 整数（默认 4） | 返回 `Content-Type: image/svg+xml; charset=utf-8` 与 `Cache-Control: public, max-age=3600`；缺省 4 模块静默区，可直接用 `<img>` 引用；`theme=cyrene` 时背景仍是纯白，只把**码点**（深色方块）换成桃粉 `#ff3fc0` → 天蓝 `#4a9af0` 的两端渐变（`<defs>` 里的 `linearGradient`，不插中间色，避免发浑），两端对白底实测对比度 3.12:1 / 2.93:1；`angle` 按 CSS 习惯给方向——`90` 从左到右（默认）、`0` 从下到上、`180` 从上到下、`45` 左下到右上，任意角度都支持；`margin` 是四周静默区的模块数，`4` 即标准静默区，`2` 会把码点挪到 `M2`；两个参数都只在 `cyrene` 主题下生效，`default` 主题忽略它们（但写错仍 400）；线上验收走「云机出图 → scp 回家机复核」，512/768/1024/2048 × 三段文本 × 两主题、四尺寸 × 五角度、512/1024 × margin 1–8 全部 `zbarimg` 可扫；错误体仍是 JSON |
| `/v1/district` | `query`（必填，≤128 字）、`level`=`province`/`city`/`district`/`street`（可选） | 只查随二进制发布的 `data/places.jsonc`（五级匹配：精确/拼音/前缀/包含/模糊），返回标准名、层级、上级、`location_key`、经纬度、别名、拼音、首字母；认不出 404，**绝不走上游**；`no-store` |
| `/v1/pinyin` | `text`（必填，≤1024 字节）、`style`=`full`/`initials`/`tone`（默认 `full`） | 字典随二进制发布；`full` 给带空格全拼、`initials` 给声母、`tone` 带声调，非汉字原样保留；多音字取字典里最常见读音 |

示例：

```bash
curl -s '127.0.0.1:9094/v1/text/base64?mode=decode&text=aGVsbG8%3D'
curl -s '127.0.0.1:9094/v1/text/hash?text=abc'
curl -s '127.0.0.1:9094/v1/convert/json?text=%7B%22a%22%3A1%7D&indent=2'
curl -s '127.0.0.1:9094/v1/time/convert?from=Asia/Shanghai&to=America/New_York&at=2026-10-30T12:00:00%2B08:00'
curl -s '127.0.0.1:9094/v1/misc/date-diff?from=2026-01-01&to=2026-10-30&unit=days'
curl -s '127.0.0.1:9094/v1/misc/random?type=uuid&count=2'
curl -s '127.0.0.1:9094/v1/image/qrcode?text=hello&size=256' -o qr.svg
curl -s '127.0.0.1:9094/v1/image/qrcode?text=hello&theme=cyrene' -o qr-cyrene.svg
curl -s '127.0.0.1:9094/v1/district?query=%E5%8D%97%E5%B2%B8'
curl -s '127.0.0.1:9094/v1/text/count?text=%E5%8D%97%E5%B2%B8%E5%8C%BA%20hello'
curl -s '127.0.0.1:9094/v1/convert/units?value=1&from=km&to=mile&kind=length'
curl -s '127.0.0.1:9094/v1/color?value=%23ff6ad9&to=hsl'
curl -s '127.0.0.1:9094/v1/pinyin?text=%E5%8D%97%E5%B2%B8%E5%8C%BA&style=initials'
```

这批接口没有 `modules.*` 开关（老接口才有）：它们只依赖二进制里的数据，配置里只需在
`ratelimit.per_module` 给它们分档。

### 限流（按服务分级）

每个模块**各自一个令牌桶**，桶按「客户端 IP + 模块」分开：`quote` 打满不影响 `time`。
额度来自 `ratelimit.per_module`，未列出模块落到 `default`，再退到 `per_minute`。
额度为 `0` 的模块完全不计数（`health`）。

| 模块 | 路径 | 每 IP 每分钟 | 说明 |
| --- | --- | --- | --- |
| `time` | `/v1/time`、`/api/v1/time`、`/v1/time/convert`、`/api/v1/time/convert` | 60 | 时钟类客户端会定时打，给最宽；时区换算共用这个桶 |
| `weather` | `/v1/weather`、`/api/v1/weather` | 20 | 上游有缓存，按地名+天数分键 |
| `quote` | `/v1/quote`、`/api/v1/quote`、`/v1/quote/categories`、`/v1/quote/count`（含 `/api/v1` 别名） | 10 | 最贵、最容易被刷；兼容路径共用同一个桶 |
| `text` | `/v1/text/base64`、`/v1/text/hash`、`/v1/text/count`（含 `/api/v1` 别名） | 30 | 纯本地计算，按 default 档 |
| `pinyin` | `/v1/pinyin`（含 `/api/v1` 别名） | 30 | 查字典纯本地，单独分档 |
| `convert` | `/v1/convert/json`、`/v1/convert/units`（含 `/api/v1` 别名） | 30 | 纯本地计算，按 default 档 |
| `color` | `/v1/color`（含 `/api/v1` 别名） | 30 | 颜色解析比四则运算略重，单独分档 |
| `misc` | `/v1/misc/date-diff`、`/v1/misc/random`（含 `/api/v1` 别名） | 30 | 纯本地计算，按 default 档 |
| `image` | `/v1/image/qrcode`（含 `/api/v1` 别名） | 30 | SVG 生成比纯文本略重，仍按 default 档 |
| `district` | `/v1/district`（含 `/api/v1` 别名） | 30 | 只查内存索引，按 default 档 |
| `almanac` | `/v1/almanac`（含 `/api/v1` 别名） | 20 | 农历要从当天往回定位节气，比纯文本工具略贵；宜忌一天不变，靠缓存挡掉重复计算 |
| `health` | `/v1/health` | 0（不计入） | 状态灯要能无限打 |
| `default` | 其他（如 `/v1/openapi.json`） | 30 | 新模块没配额度时的兜底 |

客户端 IP 的取法（`src/client_ip.rs`）：只有直连对端是回环地址（`127.0.0.0/8`、`::1`）时
才信任 `X-Forwarded-For`，并只取**最后一跳**——nginx 的 `$proxy_add_x_forwarded_for`
会把真实对端追加在末尾，客户端伪造的前缀无效；对端不是回环、或头缺失/解析失败时一律用
`ConnectInfo` 的地址。直接暴露在公网时不看代理头，避免伪造 IP 绕过限流。

超限返回 `429` + `Retry-After: <整数秒>`，且**只返回错误体，不含任何查询数据**：

```json
{"error":{"code":"rate_limited","message":"超出请求限制","hint":"请 1 分钟后再试"}}
```

nginx 层（`nginx.conf` 的 http 块）另有一道 `limit_req`：
`/v1/quote`、`/api/v1/quote` 走 `xishu_quote`（10r/m，burst=3），其余 `/v1/`、`/api/`
走 `xishu_api`（30r/m，burst=10），落地页走 `xishu_site`（120r/m，burst=40），
429 用同一段 JSON 错误体。

### 地名解析

`place` 支持标准名、别名、全拼、首字母，例如 `南岸区` / `南岸` / `nanan` / `na` /
`重庆南岸` / `长生桥` / `长河湾`。解析顺序：精确 → 拼音/首字母 → 前缀 → 包含 →
编辑距离 ≤2 的模糊（长度 ≥3）→ 上游搜索兜底；命中多条目时**层级更具体者优先**
（country < province < city < district < street），响应里给出 `matched_by` 与 `confidence`。
输入会做归一化（去首尾与中间空白、全角转半角、英文小写、去掉「市/区/县/镇」后缀再试）。
上游兜底命中的条目只写回**进程内存**，重启即失效，不落盘。

仅支持中国大陆：港澳台与海外地名（含拼音/英文写法）直接 404，不走上游兜底。

## 数据从哪里来

- **地名索引 `data/places.jsonc`**：由 `scripts/gen_places.py` 调用小米公开接口
  `https://weatherapi.market.xiaomi.com/wtr-v3/location/city/search` 批量抓取生成，
  每条都带真实的 `locationKey`（`weathercn:xxxx`）与经纬度，没有手抄坐标。
  当前 71 条：直辖市/省级 4、省会与首府 27、重庆 38 个区县、街道级 2。
  离线校验（不需要网络）：

  ```bash
  python3 scripts/gen_places.py --check
  # CHECK {"total": 71, "province": 4, "city": 27, "district": 38, "street": 2, "missing": 0}
  ```

  街道级 `长生桥镇`、`长河湾` 在上游没有同名气象站，`location_key` 与经纬度
  **复用南岸区站点**（`weathercn:101044000`），代表的是所在区县的天气，不是街道中心
  的微气候。抓取时的响应与选站依据留在 `tests/fixtures/xiaomi_places_search.json`。

- **天气**：小米天气 `wtr-v3/weather/all`，参数名与 key/sign 按 SPEC 原样使用；
  响应映射成自有形状（`current` / `daily` / `fetched_at` / `cached`），天气码保留上游
  字符串，文本用内置 0–30 映射表，未知码回「未知」。真实上游响应样例在
  `tests/fixtures/xiaomi_weather.json`，测试用它做 mock 上游，不访问外网。

- **语录 `data/quotes.jsonc`**：私有部署数据，不提交；仓库只带 `quotes.example.jsonc`。
  沿用既有的样例结构（分类 → 语录数组），支持 JSONC 注释与尾逗号，空 `value` 的条目加载时会被丢弃。
  `daily=1` 用 `daily_seed_salt` 作 HMAC 密钥，按「客户端 IP + 时区日期」生成 `daily_uuid`
  再据此取句：同一天同一 IP 恒定，不落库也不保存 IP。

- **农历与宜忌**：`lunar-rs` 1.0.0-rc1（寿星天文历算法，零第三方运行时依赖）随二进制发布，
  农历互转、干支、生肖、节气与当日宜忌全在本地算。`solar_term` 取「当天或最近一次节气」
  （从当天往回最多 16 天），`jieqi_today` 只在节气当天为 true；宜忌取建除表的结果，算不出就返回空数组。
  拼音用 `pinyin` 0.11，字典也是编译进二进制的。

## 边界

- **不保存班级/个人数据**：课程表、值日名单、作业、记事板等私事永不上服务端；
  服务端没有数据库，不落库、不种登录态 cookie、不区分用户，只读无状态。
- 不记录调用方自由文本：原始地名只在 `debug` 级日志出现，其余请求信息不落日志。
- 缓存与限流状态都在进程内存里，重启即清空；上游兜底地名不写盘。
- 只回答「所有人都一样」的公共事实，不做账号、收藏、个性化。
- 仅中国大陆天气；农历黄历由 `lunar-rs` 本地算，覆盖 1900–2100。

## 测试与验收

```bash
cargo test        # 单元 41 + 集成 38，全部离线
cargo build --release
```

集成测试 `tests/api.rs` 覆盖：地名解析（含 `南岸区/南岸/nanan/na/cq/山城/重庆南岸/长生桥/长河湾/zzzz`）、
层级优先、归一化（全角/空格/大小写）、认不出 404、上游兜底与内存写回、限流（分模块额度：
quote 第 11 次 429 且响应体只有 `error`、Retry-After 为正整数、quote 打满 time 仍 200、
换 IP 不受影响、`/api/v1/quote` 与 `/v1/quote` 共用桶、health 永不限流）、兼容路径一致性、
天气字段映射与缓存命中、
参数校验、time/almanac/openapi 形状，以及静态落地页（`www/` 存在时 `/` 与 SPA 回落都是
`text/html` + `no-cache`、`/assets/` 常年缓存、`www/` 缺失时回 JSON 404 且 API 行为不变）。
落地页用例用 tempdir 自造 base 目录，不依赖仓库里真实的 `www/`。
CORS 另有两个用例：任意来源（API、错误体、落地页、`/assets/` 静态资源）都拿到**唯一一个**
`Access-Control-Allow-Origin: *` 且不带 `Allow-Credentials`；`OPTIONS` 预检恒 204、带 CORS 头，
且不打业务、不计入限流（限额 1 的服务在 15 次预检后仍能正常 GET 一次）。

第一批本地工具各有独立用例：Base64 编解码与非法输入、hash 的已知向量（`abc` 的
MD5/SHA-1/SHA-256）、JSON 格式化/压缩与行列号错误不回显原文、时区换算双向 ISO/偏移/星期与
Unix 秒入参、日期差三种单位与负值、随机 int/string/uuid 形状与越界、二维码 SVG 的
Content-Type/缓存头/512 字节边界（以及 `theme` 缺省与 `default` 逐字节一致、`cyrene` 的
`linearGradient` 与两个色标、码点 path 引用渐变且背景仍是纯白、`angle=90` 与缺省输出逐字节一致、
`angle=45` 的四个坐标与手算相符、非法 `angle` 返回 400、非法 `theme` 返回 400），
以及行政区划的命中、层级过滤与 404（并断言 mock 上游 0 次调用）。

农历与第二批工具的用例：`/v1/almanac` 按 `date=2026-10-30` 锁定农历九月廿一、丙午年、生肖马、
三柱干支、霜降与 `jieqi_today` 的两种取值、闰月（`闰六月`）、春节当天 `festivals` 含「春节」，
非法日期（`2026-02-30`/`2026-1-1`/`1899-12-31`/`2101-01-01`）与非法时区一律 400；拼音三种风格
（`nan an qu`/`naq`/`nán àn qū`）与非汉字保留；字数统计的各类计数与空文本归零；单位换算的
km→mile、100℃→℉、1GB→1024MB、1 亩→666.67㎡，未知单位 400 且 hint 列出该类单位；颜色的
hex/rgb/hsl 互转、中英文色名与四种非法输入。每个新接口都带 `/api/v1` 兼容路径的逐字节一致性断言。
另有限流用例逐条覆盖 13 个接口的 429 与模块归属，以及 OpenAPI 的 tag 分组、中文标题/说明/
参数/字段说明（兼容路径与主接口标题一致并注明等价）。`daily=1` 另有用例验证：同 IP 同日
两次的 `daily_uuid` 与整句一致、换 IP 必换 uuid、`count>1` 共用同一 uuid、非 daily 不带该
字段且仍是 5 个字段；单元测试用独立算出的 HMAC 向量锁定 uuid 与取句下标，并验证换日期、
换 IP、换 salt 都会变。

冒烟（需先起服务）：

```bash
scripts/smoke.sh                       # 默认 http://127.0.0.1:9094
scripts/smoke.sh http://127.0.0.1:9095 # 指定地址
```

二维码可扫性（需要 `rsvg-convert` 与 `zbarimg`）走「云机出图 → 家机复核」：

```bash
scp scripts/qr-scan-cloud.sh oldhouse:/opt/xishu/   # 云机上装好两个工具后
ssh oldhouse 'bash /opt/xishu/qr-scan-cloud.sh /opt/xishu/qr-png'
scp -r oldhouse:/opt/xishu/qr-png /root/.hermes/cache/scratch/
zbarimg --quiet --raw /root/.hermes/cache/scratch/qr-png/*.png
```

云机脚本对着**已部署**的二进制取 SVG、就地栅格化：512/768/1024/2048 × 三段文本 × 两种主题，
外加四尺寸 × 五个角度（0/45/135/270/360）与 512/1024 × 静默区 1–8，共 60 张；PNG scp 回家机后用本地 `zbarimg` 再扫一遍，
两处结论一致才算通过。`scripts/qr-scan-check.sh` 留作本地开发自测。

脚本逐条断言（状态码、响应头、字段形状、地名解析结果、兼容路径响应一致、almanac 的农历字段与
非法日期、二维码两种 theme、拼音/字数/单位/颜色四件套），打印每条结果，任一失败退出码为 1。
注意：天气两条会真实访问小米上游，需要外网；网络受限时请先自行配置 HTTP 代理。

## 许可证

GPL-3.0-only，见 `LICENSE`。
