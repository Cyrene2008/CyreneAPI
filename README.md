> [!NOTE]
> `cyrene.hk` 正在办理备案、解析暂时关闭，很快就回来～ 这段时间请先用新地址：<https://api.昔涟.cn>
>
> `cyrene.hk` is temporarily offline while its ICP filing is in progress — we'll be back soon. Please use <https://api.昔涟.cn> in the meantime.

# 昔枢 CyreneAPI

昔枢是一个公开、只读的 API：可以查世界时钟、日历、节气和中国大陆天气，也可以换算尺寸、检查配色、处理文本或统计一组数字。

线上长期跑在 **https://api.cyrene.hk**，接口文档与落地页同在这个域名下，打开就能问；
**不用注册、不用 API Key**，服务本身不种登录态 cookie，也不会记住你是谁。

Rust 单二进制 `xishu`，axum 0.8 + tokio，无数据库、无账号，**只读、无状态**。
适合时钟页面、罗盘、点名器、脚本这类调用方。代码以 **GPL-3.0** 发布，
想读、想改、想拿去搭一个自己的，都请便。

- 默认监听 `127.0.0.1:9094`（若同机端口被占可在 `config.json` 改）
- 数据与配置放在二进制同目录：`config.json` + `data/`
- 接口文档：`GET /v1/openapi.json`（OpenAPI 3.1，已编译进二进制）；部署实例的版本可查 `GET /v1/health`

## 26.1 新增接口

26.1.0 新增 **16 个默认启用的 GET 接口，另有 2 个默认关闭的古诗接口**。下表是默认可用的请求，路径可直接接在本地地址 `http://127.0.0.1:9094` 后。所有业务接口另有等价的 `/api/v1/` 前缀，参数、响应及限流额度相同。完整参数、默认值和错误体见 [OpenAPI](assets/openapi.json)。

| 用途 | 请求示例 | 可以拿到什么 |
| --- | --- | --- |
| 倒计时 | `/v1/time/countdown?target=2026-09-01T08:05:00Z&at=2026-09-01T08:00:00Z` | 还剩 5 分钟：`status=future`、`delta_ms=300000`。不传 `at` 就与当前时刻比较；跨夏令时按实际经过的时间计算。 |
| 查时区名称 | `/v1/time/zones?q=new_york&limit=10` | 搜索 IANA 时区名，返回含 `America/New_York` 的列表；支持 `offset` 分页。 |
| 世界时钟 | `/v1/time/world-clock?zones=Asia/Shanghai,Europe/London&at=2024-07-01T00:00:00Z` | 上海 08:00、伦敦 01:00；一次比较最多 12 个时区，结果保持输入顺序。 |
| 月历 | `/v1/calendar/month?month=2024-02` | 闰年二月有 29 天；按周一开头排出五行，标出周末和不属于本月的补位日期。 |
| 数工作日 | `/v1/calendar/workdays?from=2024-02-29&to=2024-03-04` | 首尾都计入：共 5 天，其中工作日 3 天、周末 2 天。 |
| 推算日期 | `/v1/calendar/offset?date=2024-03-01&amount=1&unit=weekdays` | 周五往后一个工作日是 3 月 4 日；负数向前推，`unit=days` 按自然日。两项工作日工具都只按周一至周五，不含法定节假日或调休。 |
| 全年节气 | `/v1/calendar/solar-terms?year=2024` | 按 UTC+08:00 列出从小寒到冬至的 24 个日期；如清明是 4 月 4 日。支持 1900–2100 年。 |
| 日期进度 | `/v1/calendar/progress?date=2024-02-29` | 这一天是全年 366 天中的第 60 天；周、月、年分别返回第几天、总天数和此日之后剩余天数。 |
| 教学周 | `/v1/classroom/school-week?start=2026-09-02&date=2026-09-07` | 第二周、双周（`week=2`、`parity=even`）。以 `start` 所在周的周一为第一周起点；此前两字段为 `null`。 |
| 匿名分组 | `/v1/classroom/groups?size=11&groups=4` | 把 1–11 号随机分成四组，每个号出现一次，各组人数相差至多一人；无需传姓名。 |
| 进制转换 | `/v1/convert/radix?value=9007199254740993&from=10&to=16` | 结果为字符串 `"20000000000001"`；支持 2–36 进制、最多 256 位，不受 JavaScript 安全整数上限影响。 |
| 等比缩放 | `/v1/convert/aspect-ratio?width=1920&height=1080&target_width=1280` | 最简比例为 16:9，新尺寸为 1280 × 720 像素；也可改传 `target_height`。 |
| 印刷纸张 | `/v1/convert/paper?size=A4&orientation=portrait&dpi=300` | ISO A4 竖版为 210 × 297 毫米，对应 2480 × 3508 像素；支持 A0–A10、B0–B10。 |
| URL 组件编解码 | `/v1/text/url-codec?mode=decode&text=a%252Bb` | 查询层传入 `a%2Bb`，组件解码得到 `a+b`。编码时空格为 `%20`；无效转义或 UTF-8 返回 400。 |
| 文字对比度 | `/v1/color/contrast?foreground=%23777777&background=white` | 灰字对白底约 4.478:1：普通文字未达 WCAG AA，大号文字达到 AA；用未舍入的比值判定。 |
| 描述统计 | `/v1/data/statistics?values=2,4,4,4,5,5,7,9` | 共 8 个数，均值 5、中位数 4.5、总体标准差 2；也返回最小值、最大值和总和。支持 1–200 个数。 |

**可选古诗模块。** `/v1/poetry/daily`（按日期取诗）与 `/v1/poetry/search`（按题名、作者、诗句搜索）默认返回 HTTP 501、`error.code=module_disabled`，`/api/v1/poetry/*` 同样如此。需要时在 `config.json` 的 `modules` 中设 `"poetry": true` 并重启；通过 `GET /v1/health` 的 `modules.poetry` 可查看实际状态。已有配置未填写此项时仍为关闭。

关键词、时区偏移和颜色值宜交给客户端编码。例如，下面两次调用分别搜索含空格的时区名、解码字面加号：

```bash
curl -sG 'http://127.0.0.1:9094/v1/time/zones' --data-urlencode 'q=New York'
curl -sG 'http://127.0.0.1:9094/v1/text/url-codec' --data-urlencode 'mode=decode' --data-urlencode 'text=a%2Bb'
```

## 目录结构

```
CyreneAPI/
├── Cargo.toml
├── .gitignore
├── config.example.json        # 配置样例（首次启动会自动生成 config.json）
├── assets/openapi.json        # OpenAPI 3.1，主路径维护一次、兼容路径由脚本同步
├── assets/poems.json          # 内置古诗选集，附逐首校对来源
├── www/                       # 落地页构建产物（不入库，由前端仓库构建后拷入）
├── data/
│   ├── places.jsonc           # 地名索引（必需；缺失则启动失败）
│   ├── quotes.example.jsonc   # 公开的最小示例，供本地开发与测试
│   └── quotes.jsonc           # 私有语录库（不提交；缺失则 quote 模块自动关闭）
├── src/                       # config / error / cache / ratelimit / place / state / web / modules
├── scripts/
│   ├── gen_places.py          # 从小米公开接口抓取并生成 data/places.jsonc
│   ├── sync_openapi_aliases.py # 同步或检查 /api/v1 兼容文档
│   ├── package_release.py     # 打包公开文件，并验证解压后能启动
│   ├── smoke.sh               # 本地冒烟（断言式 curl）
│   └── xishu.service          # systemd 单元
└── tests/
    ├── api.rs                 # 集成测试（本地起服务 + mock 上游，离线可跑）
    └── fixtures/              # 真实小米天气 / 地名搜索响应录制
```

## 安装与运行

**使用安装包。** 在仓库的 GitHub Releases 页面下载与平台对应的压缩包和同一版本的 `SHA256SUMS`。以下以 v26.1.0 的文件名为例：

Linux x86-64（musl）：

```bash
sha256sum --ignore-missing -c SHA256SUMS
tar -xzf xishu-v26.1.0-linux-x86_64-musl.tar.gz
./xishu-v26.1.0-linux-x86_64-musl/xishu
```

Windows x64（PowerShell）：

```powershell
Get-FileHash .\xishu-v26.1.0-windows-x86_64.zip -Algorithm SHA256  # 与 SHA256SUMS 对照
Expand-Archive .\xishu-v26.1.0-windows-x86_64.zip -DestinationPath .
.\xishu-v26.1.0-windows-x86_64\xishu.exe
```

启动后，打开 `http://127.0.0.1:9094/v1/health` 可查看版本和模块状态。安装包内有地名索引、示例配置和示例语录；不含私有的 `data/quotes.jsonc`、实际运行配置 `config.json` 或前端 `www/`。首次启动会生成默认配置；如要试用语录，请在启动前把 `data/quotes.example.jsonc` 复制为 `data/quotes.jsonc`。

**从源码构建。**

```bash
cargo build --locked --release  # 产物 target/release/xishu（Windows 为 xishu.exe）
cargo test --locked             # 单元与集成用例均不访问外部服务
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

**维护者发布。** 在 GitHub 的 **Actions → Release → Run workflow** 选择要发布的分支并运行；使用 CLI 时，`gh workflow run build-release.yml --ref <分支或标签>` 可指定 ref。[Release 工作流](.github/workflows/build-release.yml) 从所选提交的 `Cargo.toml` 读取版本（例如 `26.1.0` 对应标签 `v26.1.0`），检查 OpenAPI 版本和兼容路径，在 Linux musl 和 Windows x64 上分别测试、构建，再用[打包脚本](scripts/package_release.py)解压并请求 `/v1/health`。两端通过后，工作流才创建或更新该提交的 GitHub Release，并附上两个压缩包和 `SHA256SUMS`；若同名标签已指向另一提交，工作流会停止。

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
| `/v1`、`/api/v1` 及其子路径 | API；裸前缀和未知路径都返回统一 JSON 404，不会被 `index.html` 顶掉 |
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
| `/v1/calendar/solar-terms?year=…` | `public, max-age=86400`：同一公历年的节气表可共享缓存一天 |
| 其余 API（包括随机分组和 OpenAPI 文档） | `no-store` |
| 所有错误体（含 405、429 和 5xx） | `no-store` |

落地页响应**不带** `X-Xishu-Module`——那个头只属于 API。`www/` 不存在或没有
`index.html` 时，根路径返回与 API 相同的统一错误体（`Content-Type:
application/json; charset=utf-8`、`Cache-Control: no-store`），既不会 panic 也不会 500。

## 配置 `config.json`

```json
{
  "listen": "127.0.0.1:9094",
  "default_tz": "Asia/Shanghai",
  "modules": {"time": true, "weather": true, "quote": true, "almanac": true, "poetry": false},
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
                   "pinyin": 30, "color": 30, "almanac": 20, "classroom": 30,
                   "calendar": 30, "poetry": 30, "data": 30}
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
| `modules.poetry` | bool | `false` | 控制每日古诗和诗句搜索；缺省或关闭时两者均返回 501 `module_disabled`。改为 `true` 后重启生效。 |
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

## 既有接口与通用约定

API 响应带 `X-Xishu-Module: <模块>`、`Cache-Control` 与 CORS 头。除二维码成功时返回 SVG 外，接口数据与错误体均为 `application/json; charset=utf-8`。

统一错误体：

```json
{"error":{"code":"not_found","message":"地点没有认出来","hint":"试试南岸区 或 nanan"}}
```

`error.code` 取值：`bad_request`(400) / `not_found`(404) / `rate_limited`(429) /
`upstream_error`(502) / `module_disabled`(501) / `internal`(500)。使用不支持的 HTTP 方法时返回 405，错误码为 `bad_request`。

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

`/v1/health` 与 `/v1/openapi.json` 只提供主路径；其余接口均可把 `/v1/` 换成 `/api/v1/`，由同一处理器直接应答。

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
Access-Control-Expose-Headers: X-Xishu-Module, Retry-After
Access-Control-Max-Age: 86400
```

`OPTIONS` 预检直接回 `204`，不跑业务逻辑、也不计入限流（未知路径同样如此）。
跨域的浏览器脚本可通过 `response.headers.get("X-Xishu-Module")` 读取接口所属模块，收到 429 时可读 `Retry-After` 决定等待多少秒。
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

下面的基础工具均在本地计算，不访问任何上游、不写盘、不依赖数据库，参数只用于当次请求。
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
curl -s '127.0.0.1:9094/v1/image/qrcode?text=hello&size=512' -o qr.svg
curl -s '127.0.0.1:9094/v1/image/qrcode?text=hello&theme=cyrene' -o qr-cyrene.svg
curl -s '127.0.0.1:9094/v1/district?query=%E5%8D%97%E5%B2%B8'
curl -s '127.0.0.1:9094/v1/text/count?text=%E5%8D%97%E5%B2%B8%E5%8C%BA%20hello'
curl -s '127.0.0.1:9094/v1/convert/units?value=1&from=km&to=mile&kind=length'
curl -s '127.0.0.1:9094/v1/color?value=%23ff6ad9&to=hsl'
curl -s '127.0.0.1:9094/v1/pinyin?text=%E5%8D%97%E5%B2%B8%E5%8C%BA&style=initials'
```

上表的基础工具没有单独的 `modules.*` 开关，可通过 `ratelimit.per_module` 设置额度。

### 限流（按服务分级）

每个模块**各自一个令牌桶**，桶按「客户端 IP + 模块」分开：`quote` 打满不影响 `time`。
额度来自 `ratelimit.per_module`，未列出模块落到 `default`，再退到 `per_minute`。
额度为 `0` 的模块完全不计数（`health`）。

| 模块 | 每 IP 每分钟（默认） | 适用范围 |
| --- | ---: | --- |
| `time` | 60 | 当前时间、时区换算、倒计时、时区搜索、世界时钟，共用一个桶 |
| `weather`、`almanac` | 各 20 | 天气与农历黄历，分别计数 |
| `quote` | 10 | 语录及其分类、计数接口 |
| `calendar`、`classroom`、`poetry`、`data` | 各 30 | 日历、教学周与分组、可选古诗、数值统计，按模块单独计数 |
| `text`、`convert`、`color` | 各 30 | URL 编解码归 `text`；进制、比例、纸张归 `convert`；颜色格式和对比度归 `color` |
| `misc`、`image`、`district`、`pinyin` | 各 30 | 日期差与随机数、二维码、地名、拼音，按模块单独计数 |
| `health` | 0（不计入） | `/v1/health` |
| `default` | 30 | 未单独配置的模块，例如提供 OpenAPI 文档的 `openapi` |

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

- **古诗（默认关闭）**：启用后，每日轮换和搜索使用随程序发布的[公开选集](assets/poems.json)，无需私有语录库。每首保留题名、作者、朝代、诗句及供校对的来源链接。

- **农历与宜忌**：`lunar-rs` 1.0.0-rc1（寿星天文历算法，零第三方运行时依赖）随二进制发布，
  农历互转、干支、生肖、节气与当日宜忌全在本地算。`solar_term` 取「当天或最近一次节气」
  （从当天往回最多 16 天），`jieqi_today` 只在节气当天为 true；宜忌取建除表的结果，算不出就返回空数组。
  拼音用 `pinyin` 0.11，字典也是编译进二进制的。

## 边界

- **不保存班级/个人数据**：课程表、值日名单、作业、记事板等私事永不上服务端；
  服务端没有数据库，不落库、不种登录态 cookie、不区分用户，只读无状态。
- 不记录调用方自由文本：原始地名只在 `debug` 级日志出现，其余请求信息不落日志。
- 缓存与限流状态都在进程内存里，重启即清空；上游兜底地名不写盘。
- 提供公开事实或当次计算结果，不做账号、收藏或保存个人记录；随机分组只需人数和组数。
- 仅中国大陆天气；农历黄历由 `lunar-rs` 本地算，覆盖 1900–2100。

## 测试与验收

```bash
cargo test --locked
cargo build --locked --release
```

修改接口时，先编辑 `assets/openapi.json` 的 `/v1/` 主路径及响应 schema，再同步文档站使用的内联兼容路径。检查模式只核对，不写文件：

```bash
python scripts/sync_openapi_aliases.py
python scripts/sync_openapi_aliases.py --check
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
hex/rgb/hsl 互转、中英文色名与四种非法输入。固定输入按两条路径的实际结果比对，随机接口验证结构和约束。
另有限流用例验证 429、模块归属和跨前缀共用额度，以及 OpenAPI 的 tag 分组、中文标题/说明/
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
